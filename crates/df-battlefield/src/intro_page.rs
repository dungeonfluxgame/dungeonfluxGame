//! The battle's opening on the page (`intro` decides its beats; the host holds the first turn
//! while it plays): the title, a name card per hero and per group of alike foes while the camera
//! visits them, the "versus" beat, the initiative throw, the turn order assembling into the
//! ladder and the first turn announced. Space or Escape skips it, and the settings panel's
//! "Play the opening" (`?intro=0`) turns it off; either way the host is told, so the battle goes
//! on at once. Each beat is reported to the host's effect log as it starts, for its `BATTLE intro`
//! lines. The dice tray (`dice_stage`) throws the initiative dice at the throw beat: the opening
//! holds the tray's initiative moment until then, and a token flies from each kept die to its row
//! of the ladder. When the battle sends no thrown initiative roll, each roll is a d20 chip that
//! tumbles, settles on the server's number and flies into its row instead.
use std::collections::BTreeMap;

use wasm_bindgen_futures::spawn_local;
use web_sys::{Document, HtmlElement};

use crate::dice_roll::RollKind;
use crate::dice_stage::DiceStage;
use crate::director::{Director, Focus};
use crate::fetch;
use crate::hud::{element, text_child};
use crate::intro::{
    Beat, BeatAt, INTRO_END_PART, INTRO_RECIPE, INTRO_SKIP_PART, INTRO_START_PART, IntroCard,
    OpeningView, beat_at, hold_ms, plan,
};
use crate::sprites::SpriteManifest;
use crate::turn_order_page::{
    TurnOrderPanel, add_class, page_centre, paint_portrait, restart_class,
};
use crate::wire::{BattleView, Side, VfxLogEntry, VfxLogReport, VfxPhase, vfx_log_address};

/// The throw's chips tumble for this share of the throw, then settle one after another, this far
/// apart; the totals show at the next share, the ladder assembles at the one after and the chips
/// fly into it at the last.
const TUMBLE_SHARE: f64 = 0.42;
const SETTLE_STAGGER_SHARE: f64 = 0.05;
const TOTAL_SHARE: f64 = 0.62;
const ASSEMBLE_SHARE: f64 = 0.74;
const FLY_SHARE: f64 = 0.8;
/// A tumbling chip shows a new face this often, in milliseconds.
const TUMBLE_FACE_MS: f64 = 70.0;

/// One initiative chip of the throw.
struct Chip {
    ids: Vec<String>,
    kept: u8,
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
    totals_shown: bool,
    assembled: bool,
    flown: bool,
    /// The thrown initiative roll's sequence number, when the tray throws it.
    tray_seq: Option<u64>,
    /// The tray's initiative moment is let go (at the throw, or when the opening ends).
    released: bool,
    /// Where each roller's kept die came to rest in the tray, in CSS pixels.
    landed: BTreeMap<String, [f32; 2]>,
}

/// The opening's player.
pub struct IntroPlayer {
    document: Document,
    level: String,
    place_name: String,
    root: HtmlElement,
    sprites: Option<SpriteManifest>,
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
            totals_shown: false,
            assembled: false,
            flown: false,
            tray_seq: thrown,
            released: false,
            landed: BTreeMap::new(),
        });
        dice.hold_kind(RollKind::Initiative);
        if let Some(body) = self.document.body() {
            let _ = body.toggle_attribute_with_force("data-intro", true);
        }
        ladder.set_assembling(true);
    }

    /// Plays the opening's frame at `now_ms`: a new beat replaces the last one and moves the
    /// camera; the throw's dice settle and fly into the ladder.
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
                playing.landed.insert(roller, die.at_css);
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
            self.show_beat(beat, now_ms, director, ladder, dice);
            if let Some(playing) = &mut self.playing {
                playing.shown = index;
            }
        }
        if beat.beat == Beat::Throw {
            self.throw_frame(progress, elapsed_ms, ladder);
        }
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
        if self.playing.take().is_some_and(|playing| !playing.released) {
            dice.release_kind(RollKind::Initiative, now_ms);
        }
        self.root.set_text_content(None);
        if let Some(body) = self.document.body() {
            let _ = body.toggle_attribute_with_force("data-intro", false);
        }
        ladder.set_assembling(false);
        director.hold(Focus::Follow, now_ms);
    }

    /// Puts `beat` on screen and points the camera.
    fn show_beat(
        &mut self,
        beat: BeatAt,
        now_ms: f64,
        director: &mut Director,
        ladder: &TurnOrderPanel,
        dice: &mut DiceStage,
    ) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let opening = playing.opening.clone();
        let tray = playing.tray_seq.is_some();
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
        self.root.set_text_content(None);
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
            director.hold(focus, now_ms);
        }
        let shown = match beat.beat {
            Beat::Title => self.title(),
            Beat::Card(index) => opening
                .cards
                .get(index)
                .and_then(|card| self.card(card, beat.duration_ms)),
            Beat::Versus => self.versus(&opening.cards),
            // The tray throws the dice and names the roll itself.
            Beat::Throw if tray => Some(()),
            Beat::Throw => self.throw(&opening),
            Beat::Order => {
                ladder.set_assembling(false);
                Some(())
            }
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

    fn throw(&mut self, opening: &OpeningView) -> Option<()> {
        let document = self.document.clone();
        let root = element(&document, "div", "intro-throw")?;
        text_child(
            &document,
            &root,
            "div",
            "intro-throw-caption",
            "Roll for initiative",
        )?;
        let tray = element(&document, "div", "intro-tray")?;
        let names: BTreeMap<&str, &IntroCard> = opening
            .cards
            .iter()
            .flat_map(|card| card.members.iter().map(move |id| (id.as_str(), card)))
            .collect();
        let mut chips: Vec<Chip> = Vec::new();
        for roll in &opening.rolls {
            // Alike foes share their group's roll: one chip for the group.
            if let Some(chip) = chips.iter_mut().find(|chip| {
                roll.shared && names.get(chip.ids[0].as_str()) == names.get(roll.id.as_str())
            }) {
                chip.ids.push(roll.id.clone());
                continue;
            }
            let card = names.get(roll.id.as_str());
            let side = card.map_or("neutral", |card| card.side.key());
            let chip = element(&document, "div", &format!("intro-chip {side}"))?;
            let _ = chip
                .style()
                .set_property("--chip-index", &chips.len().to_string());
            let face = text_child(&document, &chip, "div", "intro-die", "")?;
            let label = card.map_or_else(|| roll.id.clone(), |card| card.title.clone());
            text_child(&document, &chip, "div", "intro-chip-name", &label)?;
            let sign = if roll.bonus < 0 { "\u{2212}" } else { "+" };
            text_child(
                &document,
                &chip,
                "div",
                "intro-chip-total",
                &format!("{}{sign}{} = {}", roll.kept, roll.bonus.abs(), roll.total),
            )?;
            tray.append_child(&chip).ok()?;
            chips.push(Chip {
                ids: vec![roll.id.clone()],
                kept: roll.kept,
                root: chip,
                face,
                settled: false,
            });
        }
        root.append_child(&tray).ok()?;
        self.root.append_child(&root).ok()?;
        if let Some(playing) = &mut self.playing {
            playing.chips = chips;
        }
        Some(())
    }

    /// The throw `progress` of the way through, `elapsed_ms` into the opening.
    fn throw_frame(&mut self, progress: f64, elapsed_ms: f64, ladder: &TurnOrderPanel) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let tick = (elapsed_ms / TUMBLE_FACE_MS).floor() as u64;
        for (index, chip) in playing.chips.iter_mut().enumerate() {
            if chip.settled {
                continue;
            }
            if progress >= TUMBLE_SHARE + SETTLE_STAGGER_SHARE * index as f64 {
                chip.settled = true;
                chip.face.set_text_content(Some(&chip.kept.to_string()));
                add_class(
                    &chip.root,
                    if chip.kept == 20 {
                        "natural-20"
                    } else if chip.kept == 1 {
                        "natural-1"
                    } else {
                        "settled"
                    },
                );
                continue;
            }
            let face = tumble_face(&chip.ids[0], tick);
            chip.face.set_text_content(Some(&face.to_string()));
        }
        if progress >= TOTAL_SHARE && !playing.totals_shown {
            playing.totals_shown = true;
            playing.chips.iter().for_each(|chip| {
                add_class(&chip.root, "totalled");
            });
        }
        if progress >= ASSEMBLE_SHARE && !playing.assembled {
            playing.assembled = true;
            ladder.set_assembling(false);
        }
        if progress >= FLY_SHARE && !playing.flown {
            playing.flown = true;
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
            for roll in &playing.opening.rolls {
                let (Some(&[from_x, from_y]), Some([to_x, to_y])) =
                    (playing.landed.get(&roll.id), ladder.slot_point(&roll.id))
                else {
                    continue;
                };
                let side = playing
                    .opening
                    .cards
                    .iter()
                    .find(|card| card.members.contains(&roll.id))
                    .map_or("neutral", |card| card.side.key());
                let base = format!("intro-token {side}");
                let Some(token) = text_child(
                    &self.document,
                    &self.root,
                    "div",
                    &base,
                    &roll.total.to_string(),
                ) else {
                    continue;
                };
                let style = token.style();
                let _ = style.set_property("left", &format!("{from_x:.0}px"));
                let _ = style.set_property("top", &format!("{from_y:.0}px"));
                let _ =
                    style.set_property("--fly-x", &format!("{:.0}px", to_x - f64::from(from_x)));
                let _ =
                    style.set_property("--fly-y", &format!("{:.0}px", to_y - f64::from(from_y)));
                restart_class(&token, &base, "flown");
            }
        }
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
            }],
        };
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        let address = vfx_log_address(&self.level);
        spawn_local(async move {
            // Without the report the host's hold ends on its own timeout.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}

/// A tumbling chip's face at `tick` (1 to 20), different for each chip.
fn tumble_face(id: &str, tick: u64) -> u64 {
    let seed = id.bytes().fold(2_166_136_261_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(16_777_619)
    });
    (seed ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)).wrapping_mul(0xBF58_476D_1CE4_E5B9) % 20 + 1
}
