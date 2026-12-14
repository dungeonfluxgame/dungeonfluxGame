//! The battle's opening on the page (`intro` decides its beats; the host holds the first turn
//! while it plays): the title, a name card per hero and per group of alike foes while the camera
//! visits them, the "versus" beat, the initiative throw, the turn order assembling into the
//! ladder and the first turn announced. Space or Escape skips it, and the settings panel's
//! "Play the opening" (`?intro=0`) turns it off; either way the host is told, so the battle goes
//! on at once. Each beat is reported to the host's effect log as it starts, for its `BATTLE intro`
//! lines. The initiative beat shows a "Roll for Initiative" card, a row per roll with the d20, its
//! owner's name and the notes on the roll, the bonus and the total in gold: the dice tray
//! (`dice_stage`) throws the dice (the opening holds the tray's initiative moment until then) and
//! each row settles as its die comes to rest; without a thrown roll each row's d20 tumbles and
//! settles on the server's number. The order beat sorts the rows into the turn order, with the
//! note on what changed it, and flies each into its row of the ladder, which fills then. Its
//! moments are logged as `feel:initiative` (`card`, `throw`, `settle`, `sort`, `handoff`).
use std::collections::{BTreeMap, BTreeSet};

use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, HtmlElement};

use crate::dice_roll::RollKind;
use crate::dice_stage::DiceStage;
use crate::director::{Director, Focus};
use crate::fetch;
use crate::hud::{element, text_child};
use crate::intro::{
    Beat, BeatAt, INTRO_END_PART, INTRO_RECIPE, INTRO_SKIP_PART, INTRO_START_PART, InitiativeThrow,
    IntroCard, OpeningView, beat_at, hold_ms, plan,
};
use crate::sprites::SpriteManifest;
use crate::turn_order_page::{TurnOrderPanel, add_class, page_centre, paint_portrait};
use crate::wire::{BattleView, Side, VfxLogEntry, VfxLogReport, VfxPhase, vfx_log_address};

/// The throw's dice tumble for this share of the throw, then settle one after another, this far
/// apart, when the tray does not throw them; when it does, each settles as its die comes to rest
/// in the tray, and by this share at the latest.
const TUMBLE_SHARE: f64 = 0.42;
const SETTLE_STAGGER_SHARE: f64 = 0.04;
const TRAY_SETTLE_SHARE: f64 = 0.85;
/// The results sort into the turn order at the order beat's start and fly into the ladder at
/// this share of it.
const HANDOFF_SHARE: f64 = 0.5;
/// A tumbling die shows a new face this often, in milliseconds.
const TUMBLE_FACE_MS: f64 = 70.0;
/// The effect log's recipe for the initiative beat's moments (`feel:initiative`).
const INITIATIVE_FEEL: &str = "feel:initiative";

/// One result row of the initiative board: a roll, or the one roll of a group of alike foes.
struct Chip {
    ids: Vec<String>,
    kept: u8,
    total: i64,
    /// Its row in the turn order, from 0.
    place: usize,
    root: HtmlElement,
    face: HtmlElement,
    settled: bool,
}

/// An opening being played.
struct Playing {
    opening: OpeningView,
    beats: Vec<BeatAt>,
    /// The page clock at the opening's start.
    zero_ms: f64,
    /// The beat on screen, by index into `beats`.
    shown: Option<usize>,
    chips: Vec<Chip>,
    /// The board sorted into the turn order, and handed off to the ladder.
    sorted: bool,
    handed_off: bool,
    /// The thrown initiative roll's sequence number, when the tray throws it.
    tray_seq: Option<u64>,
    /// The tray's initiative moment is let go (at the throw, or when the opening ends).
    released: bool,
    /// The opening has called for initiative (its throw beat, or a later one for a page that
    /// came in after it): the music's battle-start stinger sounds then (`before_call`).
    called: bool,
    /// The rollers whose kept die came to rest in the tray.
    landed: BTreeSet<String>,
    /// The `feel:initiative` lines not sent yet.
    feel: Vec<VfxLogEntry>,
}

/// The opening's player.
pub struct IntroPlayer {
    document: Document,
    level: String,
    place_name: String,
    root: HtmlElement,
    sprites: Option<SpriteManifest>,
    portraits: BTreeMap<String, String>,
    enabled: bool,
    /// The newest opening started, skipped or found too late to play.
    handled: Option<u64>,
    playing: Option<Playing>,
}

impl IntroPlayer {
    pub fn new(document: &Document, level: &str, place_name: &str, enabled: bool) -> Option<Self> {
        let root = element(document, "div", "intro")?;
        document.body()?.append_child(&root).ok()?;
        Some(Self {
            document: document.clone(),
            level: level.to_owned(),
            place_name: place_name.to_owned(),
            root,
            sprites: None,
            portraits: BTreeMap::new(),
            enabled,
            handled: None,
            playing: None,
        })
    }

    /// The figures' art, for the cards' portraits.
    pub fn set_art(&mut self, sprites: SpriteManifest) {
        self.sprites = Some(sprites);
    }

    /// Turns the opening on or off (the dev setting); off skips one playing now.
    pub fn set_enabled(
        &mut self,
        enabled: bool,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        self.enabled = enabled;
        if !enabled {
            self.skip(now_ms, director, ladder, dice);
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// Whether an opening plays and has not called for initiative yet: the music's battle-start
    /// stinger waits for the call (`BattleAudio::hold_battle_start`).
    pub fn before_call(&self) -> bool {
        self.playing.as_ref().is_some_and(|playing| !playing.called)
    }

    /// Takes `battle`'s opening, read at `now_ms`: a new one starts (where a page already playing
    /// it is, when one is), one the host no longer holds stops. Call it before `dice` is offered
    /// the same battle, so a starting opening holds the tray's initiative moment first.
    pub fn offer(
        &mut self,
        battle: &BattleView,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        for combatant in &battle.combatants {
            if let Some(url) = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.portrait_url.as_ref())
            {
                self.portraits.insert(combatant.id.clone(), url.clone());
            }
        }
        let thrown = battle
            .dice_rolls
            .iter()
            .find(|roll| roll.kind == RollKind::Initiative)
            .map(|roll| roll.seq);
        let opening = battle.opening.as_ref();
        let same = |playing: &Playing| {
            opening.is_some_and(|opening| opening.number == playing.opening.number)
        };
        if self.playing.as_ref().is_some_and(|playing| !same(playing)) {
            // The host let it go (a step, a seek past it, its own timeout): nothing to report.
            self.stop(now_ms, director, ladder, dice);
        }
        if let Some(playing) = &mut self.playing {
            playing.tray_seq = playing.tray_seq.or(thrown);
        }
        let Some(opening) = opening else {
            return;
        };
        if self.handled == Some(opening.number) {
            return;
        }
        self.handled = Some(opening.number);
        if !self.enabled {
            self.report(opening.number, INTRO_SKIP_PART, now_ms, 0.0);
            return;
        }
        let played_ms = opening.played_ms.unwrap_or(0);
        if played_ms >= opening.hold_ms {
            return;
        }
        if opening.played_ms.is_none() {
            self.report(
                opening.number,
                INTRO_START_PART,
                now_ms,
                f64::from(opening.hold_ms),
            );
        }
        // The hold is the plan with the throw the host measured it by.
        let throw_ms = opening.hold_ms.saturating_sub(hold_ms(&opening.cards, 0));
        self.playing = Some(Playing {
            opening: opening.clone(),
            beats: plan(&opening.cards, throw_ms),
            zero_ms: now_ms - f64::from(played_ms),
            shown: None,
            chips: Vec::new(),
            sorted: false,
            handed_off: false,
            tray_seq: thrown,
            released: false,
            called: false,
            landed: BTreeSet::new(),
            feel: Vec::new(),
        });
        dice.hold_kind(RollKind::Initiative);
        if let Some(body) = self.document.body() {
            let _ = body.toggle_attribute_with_force("data-intro", true);
        }
        ladder.set_assembling(true);
    }

    /// Plays the opening's frame at `now_ms`: a new beat replaces the last one and moves the
    /// camera; the throw's results settle as their dice land, sort into the turn order and fly
    /// into the ladder.
    pub fn frame(
        &mut self,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        // The tray keeps its settled dice until they are taken: take them every frame.
        let settled = dice.take_settled();
        let Some(playing) = &mut self.playing else {
            return;
        };
        for die in settled {
            let Some(roller) = die.roller else {
                continue;
            };
            let kept = playing
                .opening
                .rolls
                .iter()
                .any(|roll| roll.id == roller && u32::from(roll.kept) == die.value);
            if Some(die.seq) == playing.tray_seq && kept {
                playing.landed.insert(roller);
            }
        }
        let elapsed_ms = now_ms - playing.zero_ms;
        let Some((beat, progress)) = beat_at(&playing.beats, elapsed_ms) else {
            let number = playing.opening.number;
            self.report(number, INTRO_END_PART, now_ms, elapsed_ms);
            self.stop(now_ms, director, ladder, dice);
            return;
        };
        let index = playing.beats.iter().position(|at| *at == beat);
        if index != playing.shown {
            self.show_beat(beat, now_ms, director, dice);
            if let Some(playing) = &mut self.playing {
                playing.shown = index;
            }
        }
        match beat.beat {
            Beat::Throw => self.throw_frame(progress, elapsed_ms, now_ms),
            Beat::Order => self.order_frame(progress, now_ms, ladder),
            _ => {}
        }
        self.send_feel();
    }

    /// Ends the opening now (Space, Escape or the setting) and tells the host.
    pub fn skip(
        &mut self,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        let Some(playing) = &self.playing else {
            return;
        };
        let (number, elapsed_ms) = (playing.opening.number, now_ms - playing.zero_ms);
        self.report(number, INTRO_SKIP_PART, now_ms, elapsed_ms);
        self.stop(now_ms, director, ladder, dice);
    }

    /// Clears the opening off the page, lets the tray's initiative moment go when it still holds
    /// it, and gives the camera back to the follow.
    fn stop(
        &mut self,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        self.send_feel();
        if self.playing.take().is_some_and(|playing| !playing.released) {
            // Ended before its throw: the throw's moment has passed with it.
            dice.drop_kind(RollKind::Initiative, now_ms);
        }
        self.root.set_text_content(None);
        if let Some(body) = self.document.body() {
            let _ = body.toggle_attribute_with_force("data-intro", false);
        }
        ladder.set_assembling(false);
        director.hold(Focus::Follow, "intro", now_ms);
    }

    /// Puts `beat` on screen and points the camera.
    fn show_beat(
        &mut self,
        beat: BeatAt,
        now_ms: f64,
        director: &mut Director,
        dice: &mut DiceStage,
    ) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let opening = playing.opening.clone();
        let tray = playing.tray_seq.is_some();
        let calls =
            !playing.called && matches!(beat.beat, Beat::Throw | Beat::Order | Beat::Announce);
        playing.called |= calls;
        if beat.beat == Beat::Throw && !playing.released {
            playing.released = true;
            dice.release_kind(RollKind::Initiative, now_ms);
        }
        self.report(
            opening.number,
            beat.beat.key(),
            now_ms,
            f64::from(beat.duration_ms),
        );
        if calls {
            // The music's battle-start stinger sounds with the call (`before_call`).
            self.feel(
                &format!("call/stinger:battle_start/beat:{}", beat.beat.key()),
                now_ms,
                0.0,
            );
        }
        // The order beat sorts the throw's board in place.
        if beat.beat != Beat::Order {
            self.root.set_text_content(None);
        }
        let focus = match beat.beat {
            Beat::Card(index) => opening
                .cards
                .get(index)
                .and_then(|card| card.members.first())
                .map(|id| Focus::Combatant(id.clone())),
            Beat::Announce => opening.first.clone().map(Focus::Combatant),
            Beat::Title | Beat::Versus | Beat::Throw | Beat::Order => Some(Focus::Battle),
        };
        if let Some(focus) = focus {
            director.hold(focus, "intro", now_ms);
        }
        let shown = match beat.beat {
            Beat::Title => self.title(),
            Beat::Card(index) => opening
                .cards
                .get(index)
                .and_then(|card| self.card(card, beat.duration_ms)),
            Beat::Versus => self.versus(&opening.cards),
            Beat::Throw => {
                self.feel("card", now_ms, f64::from(beat.duration_ms));
                let thrown = format!(
                    "throw/rolls:{}/tray:{}",
                    opening.rolls.len(),
                    if tray { "yes" } else { "no" }
                );
                self.feel(&thrown, now_ms, f64::from(beat.duration_ms));
                self.throw(&opening)
            }
            // A page that came in after the throw still sorts the results (settled at once).
            Beat::Order
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|playing| playing.chips.is_empty()) =>
            {
                self.root.set_text_content(None);
                self.throw(&opening)
            }
            Beat::Order => Some(()),
            Beat::Announce => self.announce(&opening),
        };
        if shown.is_none() {
            web_sys::console::warn_1(
                &format!("BATTLE intro beat {} refused by the page", beat.beat.key()).into(),
            );
        }
    }

    fn title(&self) -> Option<()> {
        let title = element(&self.document, "div", "intro-title")?;
        text_child(
            &self.document,
            &title,
            "div",
            "intro-kicker",
            "The battle begins",
        )?;
        text_child(
            &self.document,
            &title,
            "div",
            "intro-place",
            &self.place_name,
        )?;
        self.root.append_child(&title).ok()?;
        Some(())
    }

    fn card(&self, card: &IntroCard, duration_ms: u32) -> Option<()> {
        let document = &self.document;
        let root = element(document, "div", &format!("intro-card {}", card.side.key()))?;
        let _ = root
            .style()
            .set_property("--card-ms", &format!("{duration_ms}ms"));
        let portrait = element(document, "div", "intro-portrait")?;
        let first = card.members.first().map_or("", String::as_str);
        paint_portrait(
            &portrait,
            self.sprites.as_ref(),
            first,
            &card.kind,
            card.size,
            self.portraits.get(first).map(String::as_str),
        );
        root.append_child(&portrait).ok()?;
        let body = element(document, "div", "intro-card-body")?;
        let name = text_child(document, &body, "div", "intro-name", &card.title)?;
        if card.members.len() > 1 {
            text_child(
                document,
                &name,
                "span",
                "intro-count",
                &format!("\u{00d7}{}", card.members.len()),
            )?;
        }
        text_child(document, &body, "div", "intro-line", &card.line)?;
        if let Some(flavour) = &card.flavour {
            text_child(document, &body, "div", "intro-flavour", flavour)?;
        }
        let stats = element(document, "div", "intro-stats")?;
        let stat = |label: &str, value: String| {
            text_child(
                document,
                &stats,
                "span",
                "intro-stat",
                &format!("{label} {value}"),
            )
        };
        stat("HP", card.hit_points.to_string())?;
        if let Some(armour_class) = card.armour_class {
            stat("AC", armour_class.to_string())?;
        }
        if let Some(speed_ft) = card.speed_ft {
            stat("Speed", format!("{speed_ft} ft"))?;
        }
        body.append_child(&stats).ok()?;
        root.append_child(&body).ok()?;
        self.root.append_child(&root).ok()?;
        Some(())
    }

    fn versus(&self, cards: &[IntroCard]) -> Option<()> {
        let document = &self.document;
        let root = element(document, "div", "intro-versus")?;
        for (side, class) in [
            (Side::Heroes, "intro-side heroes"),
            (Side::Enemies, "intro-side enemies"),
        ] {
            let list = element(document, "div", class)?;
            for card in cards.iter().filter(|card| card.side == side) {
                let name = if card.members.len() > 1 {
                    format!("{} \u{00d7}{}", card.title, card.members.len())
                } else {
                    card.title.clone()
                };
                text_child(document, &list, "div", "intro-side-name", &name)?;
            }
            if side == Side::Heroes {
                root.append_child(&list).ok()?;
                text_child(document, &root, "div", "intro-vs", "VS")?;
            } else {
                root.append_child(&list).ok()?;
            }
        }
        self.root.append_child(&root).ok()?;
        Some(())
    }

    /// The initiative beat's card: "Roll for Initiative" over a row per roll (one per group of
    /// alike foes sharing theirs), in the order the cards came, each a tumbling d20, its owner's
    /// name and the notes on the roll, the bonus and the total.
    fn throw(&mut self, opening: &OpeningView) -> Option<()> {
        let document = self.document.clone();
        let card = element(&document, "div", "intro-board")?;
        let head = element(&document, "div", "intro-board-head")?;
        text_child(
            &document,
            &head,
            "div",
            "intro-board-title",
            "Roll for Initiative",
        )?;
        card.append_child(&head).ok()?;
        let board = element(&document, "div", "intro-board-rows")?;
        let names: BTreeMap<&str, &IntroCard> = opening
            .cards
            .iter()
            .flat_map(|card| card.members.iter().map(move |id| (id.as_str(), card)))
            .collect();
        // The rows come in the order the cards were shown; the order beat sorts them.
        let card_order: Vec<&str> = opening
            .cards
            .iter()
            .flat_map(|card| card.members.iter().map(String::as_str))
            .collect();
        let mut thrown: Vec<&InitiativeThrow> = opening.rolls.iter().collect();
        thrown.sort_by_key(|roll| {
            card_order
                .iter()
                .position(|id| *id == roll.id)
                .unwrap_or(usize::MAX)
        });
        let mut chips: Vec<Chip> = Vec::new();
        for roll in thrown {
            // Alike foes share their group's roll: one row for the group.
            if let Some(chip) = chips.iter_mut().find(|chip| {
                // Numbered model cards still use their group's single physical die.
                let first = opening.rolls.iter().find(|r| r.id == chip.ids[0]);
                let pair = names
                    .get(chip.ids[0].as_str())
                    .zip(names.get(roll.id.as_str()));
                (roll.shared || first.is_some_and(|r| r.shared))
                    && chip.kept == roll.kept
                    && chip.total == roll.total
                    && pair.is_some_and(|(a, b)| {
                        a.side == b.side
                            && crate::turn_order::shared_name(&a.title)
                                == crate::turn_order::shared_name(&b.title)
                    })
            }) {
                chip.ids.push(roll.id.clone());
                continue;
            }
            let card = names.get(roll.id.as_str());
            let side = card.map_or("neutral", |card| card.side.key());
            let row = element(&document, "div", &format!("intro-chip {side}"))?;
            let _ = row
                .style()
                .set_property("--chip-index", &chips.len().to_string());
            let _ = row.style().set_property("--row", &chips.len().to_string());
            let face = text_child(&document, &row, "div", "intro-die", "")?;
            let label = card.map_or_else(|| roll.id.clone(), |card| card.title.clone());
            text_child(&document, &row, "div", "intro-chip-name", &label)?;
            let sign = if roll.bonus < 0 { "\u{2212}" } else { "+" };
            text_child(
                &document,
                &row,
                "div",
                "intro-chip-bonus",
                &format!("{sign}{}", roll.bonus.abs()),
            )?;
            text_child(
                &document,
                &row,
                "div",
                "intro-chip-total",
                &roll.total.to_string(),
            )?;
            let mut notes = Vec::new();
            match roll.kept {
                20 => notes.push("Natural 20!".to_owned()),
                1 => notes.push("Natural 1".to_owned()),
                _ => {}
            }
            notes.extend(
                roll.notes.iter().map(|note| {
                    note.replace("Advantage: Remarkable Athlete", "Remarkable Athlete")
                }),
            );
            // Separate model cards can still share one initiative result.
            if let Some(card) = card
                && opening.rolls.iter().any(|other| {
                    other.shared
                        && other.id != roll.id
                        && names.get(other.id.as_str()).is_some_and(|c| {
                            c.side == card.side
                                && crate::turn_order::shared_name(&c.title)
                                    == crate::turn_order::shared_name(&card.title)
                        })
                })
                && !notes.iter().any(|note| note.contains("group"))
            {
                notes.push("One roll for the group".to_owned());
            }
            if !notes.is_empty() {
                text_child(
                    &document,
                    &row,
                    "div",
                    "intro-chip-notes",
                    &notes.join(" · "),
                )?;
            }
            board.append_child(&row).ok()?;
            chips.push(Chip {
                ids: vec![roll.id.clone()],
                kept: roll.kept,
                total: roll.total,
                place: 0,
                root: row,
                face,
                settled: false,
            });
        }
        // Each row's place in the turn order: the rolls are in it.
        let mut places: Vec<usize> = (0..chips.len()).collect();
        places.sort_by_key(|index| {
            opening
                .rolls
                .iter()
                .position(|roll| roll.id == chips[*index].ids[0])
                .unwrap_or(usize::MAX)
        });
        for (place, index) in places.into_iter().enumerate() {
            chips[index].place = place;
        }
        for chip in &mut chips {
            if chip.ids.len() > 1 {
                let count = format!(" \u{00d7}{}", chip.ids.len());
                if let Some(name) = chip.root.query_selector(".intro-chip-name").ok().flatten() {
                    let title = name.text_content().unwrap_or_default();
                    name.set_text_content(Some(&format!(
                        "{}{count}",
                        crate::turn_order::shared_name(&title)
                    )));
                }
            }
        }
        let _ = card
            .style()
            .set_property("--rows", &chips.len().max(1).to_string());
        card.append_child(&board).ok()?;
        self.root.append_child(&card).ok()?;
        if let Some(playing) = &mut self.playing {
            playing.chips = chips;
        }
        Some(())
    }

    /// The throw `progress` of the way through, `elapsed_ms` into the opening, at `now_ms`: the
    /// dice tumble, and each settles as its die comes to rest in the tray (or after the others,
    /// one by one, when the tray does not throw them).
    fn throw_frame(&mut self, progress: f64, elapsed_ms: f64, now_ms: f64) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let tick = (elapsed_ms / TUMBLE_FACE_MS).floor() as u64;
        let tray = playing.tray_seq.is_some();
        let mut settled_now = Vec::new();
        for (index, chip) in playing.chips.iter_mut().enumerate() {
            if chip.settled {
                continue;
            }
            let due = if tray {
                chip.ids.iter().any(|id| playing.landed.contains(id))
                    || progress >= TRAY_SETTLE_SHARE
            } else {
                progress >= TUMBLE_SHARE + SETTLE_STAGGER_SHARE * index as f64
            };
            if due {
                settle(chip);
                settled_now.push(format!(
                    "settle/who:{}/kept:{}/total:{}",
                    chip.ids[0], chip.kept, chip.total
                ));
                continue;
            }
            let face = tumble_face(&chip.ids[0], tick);
            chip.face.set_text_content(Some(&face.to_string()));
        }
        for part in settled_now {
            self.feel(&part, now_ms, 0.0);
        }
    }

    /// The order beat `progress` of the way through, at `now_ms`: the rows glide into the turn
    /// order with the note on what changed it while the ladder fills in, then fly into it.
    fn order_frame(&mut self, progress: f64, now_ms: f64, ladder: &TurnOrderPanel) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let mut lines: Vec<String> = Vec::new();
        if !playing.sorted {
            playing.sorted = true;
            // Keep the right side clear until the board hands off to the ladder.
            for chip in &mut playing.chips {
                settle(chip);
                let _ = chip
                    .root
                    .style()
                    .set_property("--row", &chip.place.to_string());
            }
            if let Some(note) = &playing.opening.order_note
                && let Some(call) = self.root.query_selector(".intro-board-head").ok().flatten()
            {
                let _ = text_child(&self.document, &call, "div", "intro-kicker", note);
            }
            let order: Vec<&str> = playing
                .opening
                .rolls
                .iter()
                .map(|roll| roll.id.as_str())
                .collect();
            lines.push(format!("sort/order:{}", order.join(",")));
        }
        if progress >= HANDOFF_SHARE && !playing.handed_off {
            playing.handed_off = true;
            ladder.set_assembling(false);
            for chip in &playing.chips {
                let Some([to_x, to_y]) = ladder.slot_point(&chip.ids[0]) else {
                    continue;
                };
                let [from_x, from_y] = page_centre(&chip.face);
                let style = chip.root.style();
                let _ = style.set_property("--fly-x", &format!("{:.0}px", to_x - from_x));
                let _ = style.set_property("--fly-y", &format!("{:.0}px", to_y - from_y));
                add_class(&chip.root, "flown");
            }
            lines.push(format!("handoff/rows:{}", playing.chips.len()));
        }
        for part in lines {
            self.feel(&part, now_ms, 0.0);
        }
    }

    /// Notes a `feel:initiative` line, `part` at `at_ms` lasting `duration_ms`, sent with the
    /// frame's others.
    fn feel(&mut self, part: &str, at_ms: f64, duration_ms: f64) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        playing.feel.push(VfxLogEntry {
            seq: playing.opening.number,
            recipe: INITIATIVE_FEEL.to_owned(),
            part: part.to_owned(),
            phase: VfxPhase::Start,
            at_ms,
            duration_ms,
            hit: None,
            play_ms: None,
        });
    }

    /// Sends the `feel:initiative` lines noted to the host's effect log.
    fn send_feel(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.feel.is_empty() {
            return;
        }
        let report = VfxLogReport {
            entries: std::mem::take(&mut playing.feel),
        };
        self.post(&report);
    }

    fn announce(&self, opening: &OpeningView) -> Option<()> {
        let document = &self.document;
        let first = opening.first.as_ref();
        let card = opening
            .cards
            .iter()
            .find(|card| first.is_some_and(|id| card.members.contains(id)));
        let side = card.map_or("neutral", |card| card.side.key());
        let root = element(document, "div", &format!("intro-announce {side}"))?;
        text_child(document, &root, "div", "intro-kicker", "Round 1")?;
        let name = card.map_or_else(
            || "The first combatant".to_owned(),
            |card| card.title.clone(),
        );
        text_child(
            document,
            &root,
            "div",
            "intro-first",
            &format!("{name} acts first"),
        )?;
        self.root.append_child(&root).ok()?;
        Some(())
    }

    /// Reports opening `number`'s `part` at `at_ms`, lasting `duration_ms`, to the host at once.
    fn report(&self, number: u64, part: &str, at_ms: f64, duration_ms: f64) {
        let report = VfxLogReport {
            entries: vec![VfxLogEntry {
                seq: number,
                recipe: INTRO_RECIPE.to_owned(),
                part: part.to_owned(),
                phase: VfxPhase::Start,
                at_ms,
                duration_ms,
                hit: None,
                play_ms: None,
            }],
        };
        self.post(&report);
    }

    /// Posts `report` to the host's effect log, retrying transient failures (e.g. `429`/`5xx`/
    /// network drops) with short backoff so opening `start`/`end`/`skip` acks reach the host.
    fn post(&self, report: &VfxLogReport) {
        let Ok(body) = serde_json::to_string(report) else {
            return;
        };
        let address = vfx_log_address(&self.level);
        let critical = report.entries.iter().any(|entry| {
            entry.recipe == INTRO_RECIPE
                && matches!(
                    entry.part.as_str(),
                    INTRO_START_PART | INTRO_END_PART | INTRO_SKIP_PART
                )
        });
        let window = self.document.default_view();
        spawn_local(async move {
            let delays: &[Option<u32>] = if critical {
                &[Some(250), Some(600), Some(1_200), None]
            } else {
                &[None]
            };
            for next_delay in delays {
                match fetch::post_text(&address, &body).await {
                    Ok(()) => return,
                    Err(error) => {
                        if let Some(delay_ms) = next_delay
                            && error.is_transient()
                            && let Some(window) = &window
                        {
                            crate::app::sleep_ms(window, *delay_ms).await;
                            continue;
                        }
                        if critical {
                            web_sys::console::warn_1(
                                &format!("BATTLE intro report_failed address={address} {error}")
                                    .into(),
                            );
                        }
                        return;
                    }
                }
            }
        });
    }
}

/// Shows `chip`'s die settled on its number, a natural 20 or 1 marked.
fn settle(chip: &mut Chip) {
    if chip.settled {
        return;
    }
    chip.settled = true;
    chip.face.set_text_content(Some(&chip.kept.to_string()));
    add_class(
        &chip.root,
        match chip.kept {
            20 => "natural-20",
            1 => "natural-1",
            _ => "settled",
        },
    );
}

/// A tumbling chip's face at `tick` (1 to 20), different for each chip.
fn tumble_face(id: &str, tick: u64) -> u64 {
    let seed = id.bytes().fold(2_166_136_261_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(16_777_619)
    });
    (seed ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xBF58_476D_1CE4_E5B9) % 20 + 1
}
