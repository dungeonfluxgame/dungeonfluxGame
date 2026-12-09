//! The battle's opening (owner request, 2026-12-08: "add a character introduction ... also do the
//! beginning turn order throw at the start of the battle"): a name card for each hero and each
//! group of alike foes, a "versus" beat between the sides, the initiative throw, the turn order
//! assembling and the first turn announced.
//!
//! The host decides it: it builds the [`OpeningView`] from the battle at its start, holds the
//! first turn for [`hold_ms`] (the presentation hold; the rules, dice and recording are
//! untouched) and sends the view while it holds. The page plays the beats [`plan`] lays out, at
//! the same times the host's hold was measured by, and reports its start and end through the
//! effect log ([`INTRO_RECIPE`]); the end releases the hold early. Kept free of the page so both
//! sides share one schedule and it is tested natively.

use serde::{Deserialize, Serialize};

use crate::wire::{CreatureSize, Side};

/// The effect log's recipe for the opening's beats (`VfxLogEntry::recipe`); its `seq` is the
/// opening's [`OpeningView::number`].
pub const INTRO_RECIPE: &str = "intro";
/// The effect log part a page sends when it starts playing an opening.
pub const INTRO_START_PART: &str = "start";
/// The effect log part a page sends when its opening ended (played out or skipped): the host
/// releases the hold.
pub const INTRO_END_PART: &str = "end";
/// The effect log part a page sends when its opening was skipped (a key, the setting): the host
/// releases the hold.
pub const INTRO_SKIP_PART: &str = "skip";

/// The opening's title beat (the place and "the battle begins"), in milliseconds.
pub const TITLE_MS: u32 = 900;
/// A name card stays up between these, so it reads across a room; many cards share
/// [`CARDS_BUDGET_MS`] down to the shortest.
pub const CARD_MS_LONGEST: u32 = 1600;
pub const CARD_MS_SHORTEST: u32 = 1200;
pub const CARDS_BUDGET_MS: u32 = 7000;
/// The "versus" beat between the heroes' cards and the foes'.
pub const VERSUS_MS: u32 = 1000;
/// The initiative throw, until the dice moment tells its own length.
pub const THROW_MS: u32 = 3200;
/// The results sorting into the turn order and flying into the tracker.
pub const ORDER_MS: u32 = 1600;
/// The first turn announced.
pub const ANNOUNCE_MS: u32 = 1100;
/// The host keeps holding this long past the plan's end before it gives up on a page that never
/// reported the end (a closed TV, a slow network).
pub const HOLD_MARGIN_MS: u32 = 1500;

/// The opening the host holds the first turn for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningView {
    /// Counts the openings the host has shown since it started: a new number is an opening to
    /// play (a new battle, a restart, a replay sought back to its start).
    pub number: u64,
    /// The name cards, heroes first, in the order they are shown.
    pub cards: Vec<IntroCard>,
    /// Each combatant's initiative roll, in turn order.
    pub rolls: Vec<InitiativeThrow>,
    /// The combatant whose turn comes first.
    pub first: Option<String>,
    /// How long the host holds the first turn for the opening, in milliseconds ([`hold_ms`]).
    pub hold_ms: u32,
    /// How far into the opening a page is, in milliseconds; `None` before any page started it.
    pub played_ms: Option<u32>,
    /// What changed the order after the throw (the rules' `initiative_order` event's words, with
    /// the features that changed it), shown as the order sorts.
    #[serde(default)]
    pub order_note: Option<String>,
}

/// One name card: a hero, or a group of alike foes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntroCard {
    pub side: Side,
    /// The combatants it introduces, by id; the first is the one the camera visits.
    pub members: Vec<String>,
    /// The name shown (`Brannoch`, `Goblin`).
    pub title: String,
    /// The rules' creature kind of its members, for their art.
    pub kind: String,
    pub size: CreatureSize,
    /// What it is: `Level 3 Fighter`, `Goblin Warrior, Challenge 1/4`.
    pub line: String,
    /// A short line from the data when it has one: `Human, Champion`, `Small fey`.
    pub flavour: Option<String>,
    pub hit_points: i64,
    pub armour_class: Option<i64>,
    pub speed_ft: Option<i64>,
}

/// One combatant's initiative roll (the rules' `initiative` event).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitiativeThrow {
    pub id: String,
    /// The d20s thrown: two with Advantage or Disadvantage.
    pub faces: Vec<u8>,
    /// The d20 that counts.
    pub kept: u8,
    pub bonus: i64,
    pub total: i64,
    /// Its place in the turn order, from 1.
    pub position: u32,
    /// The roll is its group's: alike foes share one (SRD 5.2.1, Initiative).
    pub shared: bool,
    pub surprised: bool,
    /// What shaped the roll, in words, shown under its result: Advantage or Disadvantage and
    /// why, a roll shared with alike foes, a tie kept in the encounter's order.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One beat of the opening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    Title,
    /// The card at this index of [`OpeningView::cards`].
    Card(usize),
    Versus,
    Throw,
    Order,
    Announce,
}

impl Beat {
    /// Its name in the `BATTLE intro` log lines.
    pub fn key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Card(_) => "card",
            Self::Versus => "versus",
            Self::Throw => "throw",
            Self::Order => "order",
            Self::Announce => "announce",
        }
    }
}

/// A beat and when it plays, in milliseconds from the opening's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatAt {
    pub beat: Beat,
    pub start_ms: u32,
    pub duration_ms: u32,
}

impl BeatAt {
    pub fn end_ms(&self) -> u32 {
        self.start_ms + self.duration_ms
    }
}

/// How long each card stays up when there are `cards` of them.
pub fn card_ms(cards: usize) -> u32 {
    let shared = CARDS_BUDGET_MS / u32::try_from(cards.max(1)).unwrap_or(u32::MAX);
    shared.clamp(CARD_MS_SHORTEST, CARD_MS_LONGEST)
}

/// The opening's beats for `cards`, with a throw `throw_ms` long: the title, the heroes' cards,
/// the versus beat (only when both sides have cards), the foes' cards, the throw, the order and
/// the announcement, one after another.
pub fn plan(cards: &[IntroCard], throw_ms: u32) -> Vec<BeatAt> {
    let each_ms = card_ms(cards.len());
    let both_sides = [Side::Heroes, Side::Enemies]
        .iter()
        .all(|side| cards.iter().any(|card| card.side == *side));
    let mut beats = Vec::new();
    let mut at_ms = 0;
    let mut push = |beat: Beat, duration_ms: u32| {
        beats.push(BeatAt {
            beat,
            start_ms: at_ms,
            duration_ms,
        });
        at_ms += duration_ms;
    };
    push(Beat::Title, TITLE_MS);
    let mut versus_shown = false;
    for (index, card) in cards.iter().enumerate() {
        if both_sides && !versus_shown && card.side == Side::Enemies {
            push(Beat::Versus, VERSUS_MS);
            versus_shown = true;
        }
        push(Beat::Card(index), each_ms);
    }
    push(Beat::Throw, throw_ms);
    push(Beat::Order, ORDER_MS);
    push(Beat::Announce, ANNOUNCE_MS);
    beats
}

/// The opening's whole length, the presentation hold: the end of its last beat.
pub fn hold_ms(cards: &[IntroCard], throw_ms: u32) -> u32 {
    plan(cards, throw_ms).last().map_or(0, BeatAt::end_ms)
}

/// The beat playing `elapsed_ms` into `beats`, and how far through it, 0 to 1; `None` once the
/// last beat has ended.
pub fn beat_at(beats: &[BeatAt], elapsed_ms: f64) -> Option<(BeatAt, f64)> {
    let beat = beats
        .iter()
        .find(|beat| elapsed_ms < f64::from(beat.end_ms()))?;
    let into_ms = (elapsed_ms - f64::from(beat.start_ms)).max(0.0);
    Some((*beat, into_ms / f64::from(beat.duration_ms.max(1))))
}
