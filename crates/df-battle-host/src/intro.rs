//! The battle's opening, the host's side (`df_battlefield::intro` has the schedule): the name
//! cards and initiative rolls read from the battle at its start, the turn order the page's
//! tracker shows, and the presentation hold. While the battle shows its opening (a new battle, a
//! restart, a replay sought back to its start) the arena's paced ticks wait for the opening to
//! play: until a page reports its end or skip, or on their own after the opening's length and a
//! margin, so a closed TV never stalls the fight. The hold stands still while the battle is
//! paused, as the page's opening does (`HoldClock`). The hold is presentation only: the rules,
//! the dice and the recording are untouched, and a dev step still plays at once.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use df_battle_script::BattleSnapshot;
use df_battlefield::intro::{
    HOLD_MARGIN_MS, INTRO_END_PART, INTRO_RECIPE, INTRO_SKIP_PART, INTRO_START_PART,
    InitiativeThrow, IntroCard, OpeningView, THROW_MS, hold_ms,
};
use df_battlefield::turn_order::TurnSlot;
use df_battlefield::wire::{CombatantView, Side, VfxLogEntry, VfxLogReport};

use crate::dice::{DicePoll, HoldClock};
use crate::feed::title_words;
use crate::routes::BattleHost;
use crate::view::{combatant_view, number_shared_names};

/// The rules' event of one combatant's initiative roll, of a feature changing the order after
/// it, and of the battle's start.
const INITIATIVE_EVENT: &str = "initiative";
const ORDER_EVENT: &str = "initiative_order";
const START_EVENT: &str = "battle_start";

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Why a hold ended, as its log line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldEnd {
    /// A page played the opening out.
    Page,
    /// A page skipped it (a key, the setting).
    Skip,
    /// No page reported its end in time.
    Timeout,
    /// A dev step played on.
    Step,
    /// The battle was moved off its start.
    Seek,
    /// A new opening took its place (a restart, a seek back to the start).
    Replaced,
}

impl HoldEnd {
    pub fn key(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Skip => "skip",
            Self::Timeout => "timeout",
            Self::Step => "step",
            Self::Seek => "seek",
            Self::Replaced => "replaced",
        }
    }
}

/// The opening `snapshot` shows, when it is a battle at its start: the rules rolled initiative
/// and no round has passed. Its number is 0 until the clock shows it.
pub fn opening_of(snapshot: &BattleSnapshot) -> Option<OpeningView> {
    let turn = snapshot.turn.as_ref()?;
    if turn.get("round").and_then(Value::as_u64) != Some(1)
        || !snapshot.feed.iter().any(|event| event.name == START_EVENT)
    {
        return None;
    }
    let order = order_of(snapshot);
    let mut rolls: Vec<InitiativeThrow> = snapshot
        .feed
        .iter()
        .filter(|event| event.name == INITIATIVE_EVENT)
        .filter_map(|event| throw_of(&event.payload, &order))
        .collect();
    if rolls.is_empty() {
        return None;
    }
    rolls.sort_by_key(|roll| roll.position);
    note_ties(&mut rolls);
    let cards = cards_of(snapshot);
    let hold = hold_ms(&cards, THROW_MS);
    Some(OpeningView {
        number: 0,
        cards,
        rolls,
        first: turn
            .get("active")
            .and_then(Value::as_str)
            .map(str::to_owned),
        hold_ms: hold,
        played_ms: None,
        order_note: order_note(snapshot),
    })
}

/// The words of the rules' `initiative_order` event (`rules/words.lua`), with the features that
/// changed the order; `None` when no feature changed it.
fn order_note(snapshot: &BattleSnapshot) -> Option<String> {
    let payload = &snapshot
        .feed
        .iter()
        .rfind(|event| event.name == ORDER_EVENT)?
        .payload;
    let text = payload.get("text").and_then(Value::as_str)?.to_owned();
    let features: Vec<String> = payload
        .get("notes")
        .and_then(Value::as_array)
        .map(|notes| {
            notes
                .iter()
                .filter_map(Value::as_str)
                .map(title_words)
                .collect()
        })
        .unwrap_or_default();
    Some(if features.is_empty() {
        text
    } else {
        format!("{text} ({})", features.join(", "))
    })
}

/// Notes each roll whose total another roll (not its own group's) shares: the tie keeps the
/// encounter's order (`rules/initiative.lua`). `rolls` are in turn order.
fn note_ties(rolls: &mut [InitiativeThrow]) {
    let tied: Vec<bool> = rolls
        .iter()
        .map(|roll| {
            rolls
                .iter()
                .any(|other| other.id != roll.id && other.total == roll.total && !other.shared)
                && !roll.shared
        })
        .collect();
    for (roll, tied) in rolls.iter_mut().zip(tied) {
        if tied {
            roll.notes.push(format!(
                "Tied at {}: the encounter's order breaks it",
                roll.total
            ));
        }
    }
}

/// The words of a roll's Advantage or Disadvantage and why (`mode` and its reasons), and of a
/// roll shared with alike foes.
fn roll_notes(payload: &Value) -> Vec<String> {
    let reasons = |key: &str| -> Vec<String> {
        payload
            .get(key)
            .and_then(Value::as_array)
            .map(|reasons| {
                reasons
                    .iter()
                    .filter_map(Value::as_str)
                    .map(title_words)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut notes = Vec::new();
    for (key, label) in [("advantage", "Advantage"), ("disadvantage", "Disadvantage")] {
        let why = reasons(key);
        if !why.is_empty() {
            notes.push(format!("{label}: {}", why.join(", ")));
        }
    }
    if payload.get("shared_roll").and_then(Value::as_bool) == Some(true) {
        notes.push("One roll for the group".to_owned());
    }
    notes
}

/// The turn order's ids, in order.
fn order_of(snapshot: &BattleSnapshot) -> Vec<String> {
    snapshot
        .turn
        .as_ref()
        .and_then(|turn| turn.get("order"))
        .and_then(Value::as_array)
        .map(|order| {
            order
                .iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// One `initiative` event's roll, placed by `order` (the order after any feature changed it).
fn throw_of(payload: &Value, order: &[String]) -> Option<InitiativeThrow> {
    let id = payload.get("who")?.as_str()?.to_owned();
    let number = |key: &str| payload.get(key).and_then(Value::as_i64);
    let flag = |key: &str| payload.get(key).and_then(Value::as_bool) == Some(true);
    let die = |value: &Value| value.as_u64().and_then(|face| u8::try_from(face).ok());
    let position = order
        .iter()
        .position(|one| *one == id)
        .and_then(|index| u32::try_from(index + 1).ok())
        .or_else(|| number("position").and_then(|position| u32::try_from(position).ok()))?;
    Some(InitiativeThrow {
        faces: payload
            .get("faces")
            .and_then(Value::as_array)
            .map(|faces| faces.iter().filter_map(die).collect())
            .unwrap_or_default(),
        kept: payload.get("kept").and_then(die)?,
        bonus: number("bonus").unwrap_or(0),
        total: number("total")?,
        position,
        shared: flag("shared_roll"),
        surprised: flag("surprised"),
        notes: roll_notes(payload),
        id,
    })
}

/// The name cards: each hero alone, then the foes, alike ones (the same kind and name) together,
/// in the battle's spawn order.
fn cards_of(snapshot: &BattleSnapshot) -> Vec<IntroCard> {
    let mut shown: Vec<(CombatantView, String, Option<&Value>)> = snapshot
        .combatants
        .iter()
        .filter_map(|combatant| {
            let view = combatant_view(combatant).ok()?;
            let stats = combatant.components.get("Stats");
            let name = view.name.clone();
            Some((view, name, stats))
        })
        .collect();
    let mut views: Vec<CombatantView> = shown.iter().map(|(view, _, _)| view.clone()).collect();
    number_shared_names(&mut views);
    for ((view, _, _), numbered) in shown.iter_mut().zip(views) {
        view.name = numbered.name;
    }
    let mut cards: Vec<IntroCard> = Vec::new();
    for side in [Side::Heroes, Side::Enemies] {
        for (view, base_name, stats) in shown.iter().filter(|(view, _, _)| view.side == side) {
            let alike = side == Side::Enemies
                && cards.iter_mut().any(|card| {
                    let same =
                        card.side == side && card.kind == view.kind && card.title == *base_name;
                    if same {
                        card.members.push(view.id.clone());
                    }
                    same
                });
            if alike {
                continue;
            }
            let lone_title = if side == Side::Heroes {
                view.name.clone()
            } else {
                base_name.clone()
            };
            cards.push(card_of(view, lone_title, *stats));
        }
    }
    cards
}

/// The card of `view` titled `title`, its lines from its `Stats` component.
fn card_of(view: &CombatantView, title: String, stats: Option<&Value>) -> IntroCard {
    let text = |key: &str| {
        stats
            .and_then(|stats| stats.get(key))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let number = |key: &str| {
        stats
            .and_then(|stats| stats.get(key))
            .and_then(Value::as_i64)
    };
    let (line, flavour) = match view.side {
        Side::Heroes => {
            let class = text("class").map_or_else(|| title_words(&view.kind), title_words);
            let line = match number("level") {
                Some(level) => format!("Level {level} {class}"),
                None => class,
            };
            let parts: Vec<String> = ["species", "subclass"]
                .into_iter()
                .filter_map(text)
                .map(title_words)
                .collect();
            (line, (!parts.is_empty()).then(|| parts.join(", ")))
        }
        Side::Enemies => {
            let stat_name = text("name").map(str::to_owned);
            let challenge = text("cr").map(|cr| format!("CR {cr}"));
            let line = match (stat_name.filter(|name| *name != title), challenge) {
                (Some(name), Some(challenge)) => format!("{name}, {challenge}"),
                (Some(name), None) => name,
                (None, Some(challenge)) => challenge,
                (None, None) => title_words(&view.kind),
            };
            let flavour = text("creature_type").map(|kind| {
                format!(
                    "{} {}",
                    title_words(view.size.key()),
                    kind.replace('_', " ")
                )
            });
            (line, flavour)
        }
    };
    IntroCard {
        side: view.side,
        members: vec![view.id.clone()],
        title,
        kind: view.kind.clone(),
        size: view.size,
        line,
        flavour,
        hit_points: view.maximum,
        armour_class: number("ac"),
        speed_ft: number("speed"),
    }
}

/// Each combatant's place in `snapshot`'s turn order: its initiative total and whether it has
/// used its Reaction.
pub fn turn_order(snapshot: &BattleSnapshot) -> Vec<TurnSlot> {
    let initiative = snapshot
        .turn
        .as_ref()
        .and_then(|turn| turn.get("initiative"));
    let reactions: BTreeMap<&str, bool> = snapshot
        .combatants
        .iter()
        .filter_map(|combatant| {
            let id = combatant.components.get("Combatant")?.get("id")?.as_str()?;
            let left = combatant
                .components
                .get("Resources")?
                .get("reaction")?
                .as_i64()?;
            Some((id, left <= 0))
        })
        .collect();
    order_of(snapshot)
        .into_iter()
        .map(|id| TurnSlot {
            initiative: initiative
                .and_then(|initiative| initiative.get(&id))
                .and_then(|entry| entry.get("total"))
                .and_then(Value::as_i64),
            reaction_used: reactions.get(id.as_str()).copied().unwrap_or(false),
            id,
        })
        .collect()
}

/// The opening a battle shows and its hold.
struct Held {
    view: OpeningView,
    /// When the battle began showing it.
    shown_at: Instant,
    /// When the first page started playing it.
    played_at: Option<Instant>,
    /// The throw was measured by its dice moment ([`OpeningClock::measure_throw`]).
    throw_measured: bool,
    /// The hold's end, frozen while the battle is paused.
    clock: HoldClock,
    /// When the battle was paused, while it is, and how long it stood paused since the page
    /// started the opening: the page's opening stands still as long.
    paused_at: Option<Instant>,
    paused_for: Duration,
}

impl Held {
    /// Holds for the opening and the margin from `from` (its showing or a page's start).
    fn hold_from(&mut self, from: Instant, now: Instant) {
        let length = u64::from(self.view.hold_ms) + u64::from(HOLD_MARGIN_MS);
        self.clock
            .hold_until(from + Duration::from_millis(length), now);
    }

    /// How far into the opening the page is at `now`, its pauses left out.
    fn played_ms(&self, now: Instant) -> Option<u32> {
        let played_at = self.played_at?;
        let until = self.paused_at.unwrap_or(now);
        let played = until
            .saturating_duration_since(played_at)
            .saturating_sub(self.paused_for);
        Some(u32::try_from(played.as_millis()).unwrap_or(u32::MAX))
    }
}

/// Numbers the openings every battle of the host shows, so a page tells a new one from one it
/// played even when a battle is replaced by another.
static NEXT_OPENING: AtomicU64 = AtomicU64::new(1);

/// A battle's opening and the hold on its paced ticks.
#[derive(Default)]
pub struct OpeningClock {
    held: Option<Held>,
}

impl OpeningClock {
    /// The battle on `level` shows `opening` from `now` (none: it shows no opening); a held one
    /// before it ends.
    pub fn show(&mut self, level: &str, opening: Option<OpeningView>, now: Instant) {
        self.end(level, HoldEnd::Replaced, now);
        let Some(mut view) = opening else {
            return;
        };
        view.number = NEXT_OPENING.fetch_add(1, Ordering::Relaxed);
        record(format!(
            "BATTLE intro hold level={level} number={} hold_ms={} cards={} rolls={} first={}",
            view.number,
            view.hold_ms,
            view.cards.len(),
            view.rolls.len(),
            view.first.as_deref().unwrap_or("none")
        ));
        let mut held = Held {
            view,
            shown_at: now,
            played_at: None,
            throw_measured: false,
            clock: HoldClock::default(),
            paused_at: None,
            paused_for: Duration::ZERO,
        };
        held.hold_from(now, now);
        self.held = Some(held);
    }

    /// Stops the hold at `now`, the battle paused: the page's opening stands still with it.
    pub fn freeze(&mut self, level: &str, now: Instant) {
        let Some(held) = &mut self.held else {
            return;
        };
        if held.paused_at.is_some() {
            return;
        }
        held.paused_at = Some(now);
        held.clock.freeze(now);
        record(format!(
            "BATTLE intro hold frozen level={level} number={} played_ms={}",
            held.view.number,
            held.played_ms(now).unwrap_or(0)
        ));
    }

    /// Starts the hold again at `now`, keeping the time it had left.
    pub fn thaw(&mut self, level: &str, now: Instant) {
        let Some(held) = &mut self.held else {
            return;
        };
        let Some(paused_at) = held.paused_at.take() else {
            return;
        };
        if held.played_at.is_some() {
            held.paused_for += now.saturating_duration_since(paused_at);
        }
        let by = held.clock.thaw(now);
        record(format!(
            "BATTLE intro hold thawed level={level} number={} paused_ms={}",
            held.view.number,
            by.as_millis()
        ));
    }

    /// Ends the hold for `reason`, logging how long it held.
    pub fn end(&mut self, level: &str, reason: HoldEnd, now: Instant) {
        let Some(held) = self.held.take() else {
            return;
        };
        record(format!(
            "BATTLE intro end level={level} number={} reason={} held_ms={} played={}",
            held.view.number,
            reason.key(),
            now.duration_since(held.shown_at).as_millis(),
            held.played_at.is_some()
        ));
    }

    /// The initiative throw lasts `throw_ms` (its dice moment, from the throws the host made):
    /// the hold is measured again with it, once, before a page has started the opening.
    pub fn measure_throw(&mut self, level: &str, throw_ms: u32) {
        let Some(held) = &mut self.held else {
            return;
        };
        if held.throw_measured || held.played_at.is_some() || throw_ms == 0 {
            return;
        }
        held.throw_measured = true;
        held.view.hold_ms = hold_ms(&held.view.cards, throw_ms);
        let shown_at = held.shown_at;
        held.hold_from(shown_at, shown_at);
        record(format!(
            "BATTLE intro throw_measured level={level} number={} throw_ms={throw_ms} hold_ms={}",
            held.view.number, held.view.hold_ms
        ));
    }

    /// Polls the opening hold at `now`, returning [`DicePoll::Resumed`] once when the hold
    /// expires by timeout so callers can notify watchers that the opening ended.
    pub fn poll(&mut self, level: &str, now: Instant) -> DicePoll {
        let Some(held) = &mut self.held else {
            return DicePoll::Free;
        };
        if held.clock.poll(now) == DicePoll::Held {
            return DicePoll::Held;
        }
        self.end(level, HoldEnd::Timeout, now);
        DicePoll::Resumed
    }

    /// Whether the paced ticks wait at `now`; a hold past its deadline ends here.
    pub fn holds(&mut self, level: &str, now: Instant) -> bool {
        self.poll(level, now) == DicePoll::Held
    }

    /// The opening held at `now`, with how far a page has played it.
    pub fn view(&mut self, level: &str, now: Instant) -> Option<OpeningView> {
        if !self.holds(level, now) {
            return None;
        }
        let held = self.held.as_ref()?;
        let mut view = held.view.clone();
        view.played_ms = held.played_ms(now);
        Some(view)
    }

    /// A page reported `part` of opening `number`: its start begins the play (the first page's
    /// counts), its end or skip releases the hold. Another opening's report changes nothing.
    pub fn page_report(&mut self, level: &str, number: u64, part: &str, now: Instant) {
        let Some(held) = &mut self.held else {
            return;
        };
        if held.view.number != number {
            return;
        }
        match part {
            INTRO_START_PART if held.played_at.is_none() => {
                held.played_at = Some(now);
                held.hold_from(now, now);
            }
            INTRO_END_PART => {
                // If the start report was lost transiently, an end report still confirms the page
                // played the opening through.
                held.played_at.get_or_insert(now);
                self.end(level, HoldEnd::Page, now);
            }
            INTRO_SKIP_PART => self.end(level, HoldEnd::Skip, now),
            _ => {}
        }
    }
}

/// The `BATTLE intro` line of one beat a page reported on `level`.
pub fn log_line(level: &str, entry: &VfxLogEntry) -> String {
    format!(
        "BATTLE intro {} level={} number={} at_ms={:.0} duration_ms={:.0}",
        crate::routes::sanitize_log_token(&entry.part),
        crate::routes::sanitize_log_token(level),
        entry.seq,
        entry.at_ms,
        entry.duration_ms
    )
}

/// Takes the opening's entries out of a page's effect `report` on `level`: logs each as a
/// `BATTLE intro` line and hands it to the level's battle; returns the rest.
pub async fn take_page_reports(
    host: &Arc<BattleHost>,
    level: &str,
    mut report: VfxLogReport,
) -> VfxLogReport {
    let (intro, effects): (Vec<VfxLogEntry>, Vec<VfxLogEntry>) = report
        .entries
        .into_iter()
        .partition(|entry| entry.recipe == INTRO_RECIPE);
    report.entries = effects;
    if intro.is_empty() {
        return report;
    }
    let arena = host.running(level).await;
    for entry in intro.iter().take(crate::vfx::MOST_LOG_ENTRIES) {
        record(log_line(level, entry));
        if let Some(arena) = &arena {
            arena.opening_report(entry.seq, &entry.part);
        }
    }
    report
}
