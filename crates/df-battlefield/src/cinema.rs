//! The page's cinema: the camera's feel (`feel`), the beats that drive it (`beats`), the floating
//! numbers (`floaters`) and the settings panel's "Camera feel" section. The page calls it at
//! four points: when it shows a new read of the battle (`observe`), at the start of each frame for
//! the stage's clock (`advance`), for the frame's camera and grade (`film`, `grade`) and after the
//! frame for the numbers (`place`). It only presents what the host's battle showed.
use wasm_bindgen::JsValue;
use web_sys::Document;

use crate::beats::{BeatContext, beats};
use crate::camera::CameraFrame;
use crate::controls::{ControlPanel, Slider, Toggle};
use crate::director::Director;
use crate::feel::{CameraFeel, FeelSettings, Kick};
use crate::figures::height_m;
use crate::floaters::Floaters;
use crate::follow::Spring;
use crate::look::{FEEL_HIT_STOP_RANGE_MS, FEEL_INTENSITY_RANGE, feel_query};
use crate::motion::space_centre;
use crate::vfx_stage::{LogClock, VfxStage};
use crate::wire::{BattleView, CombatantView, FeedLine, GradeSettings};

/// How long a two-shot holds after its blow lands, in milliseconds.
const TWO_SHOT_AFTER_MS: f64 = 700.0;
/// How long the camera settles on a fallen combatant, in seconds.
const DEATH_BEAT_S: f32 = crate::beats::FALL_INSERT_MS as f32 * 0.001;
/// A number with nothing landing to place it starts this high up its combatant, as a share of
/// its height.
const CHEST_SHARE: f32 = 0.6;
/// Keep dark cloth and stone readable during the desaturated fall insert.
const DEATH_LIFT_EV: f32 = 0.12;
/// How long a two-shot glides out of the way of a dice moment, an opening or a finisher (and
/// back), in seconds: a layout change, never a cut.
const SHOT_GATE_GLIDE_S: f32 = 0.6;

/// The "Camera feel" section of the settings panel.
struct FeelControls {
    enabled: Toggle,
    intensity: Slider,
    hit_stop: Slider,
}

impl FeelControls {
    fn new(panel: &mut ControlPanel, settings: &FeelSettings) -> Option<Self> {
        let section = panel.section("Camera feel")?;
        let (least, most) = FEEL_INTENSITY_RANGE;
        let (shortest, longest) = FEEL_HIT_STOP_RANGE_MS;
        Some(Self {
            enabled: panel.toggle(&section, "On", settings.enabled)?,
            intensity: panel.slider(
                &section,
                "Intensity",
                (least, most, 0.05),
                2,
                settings.intensity,
            )?,
            hit_stop: panel.slider(
                &section,
                "Hit-stop ms",
                (shortest, longest, 5.0),
                0,
                settings.hit_stop_ms,
            )?,
        })
    }

    fn read(&self) -> FeelSettings {
        FeelSettings {
            enabled: self.enabled.on(),
            intensity: self.intensity.value(),
            hit_stop_ms: self.hit_stop.value(),
        }
    }
}

pub struct Cinema {
    feel: CameraFeel,
    reactions: crate::beats::ReactionMatte,
    controls: Option<FeelControls>,
    floaters: Option<Floaters>,
    /// The page's clock on the last advance.
    page_ms: f64,
    /// How much a two-shot may lean the camera now, 0 to 1: none while the screen is held.
    shot_gate: Spring,
    /// The page's clock when the gate last moved.
    gate_ms: Option<f64>,
}

/// When a read's rolls land, on the stage's clock: its hits' stop and shake wait for the first,
/// its falls and numbers for the last (the damage).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landed<'a> {
    pub first_ms: f64,
    pub last_ms: f64,
    /// Per-roll reveal timestamps `(seq, at_ms)` so multi-strike batches release each floating
    /// damage number on its own roll's reveal rather than waiting for the final strike.
    pub reveals: &'a [(u64, f64)],
}

impl Cinema {
    pub fn new(document: &Document, panel: &mut ControlPanel, settings: FeelSettings) -> Self {
        Self {
            feel: CameraFeel::new(settings),
            reactions: Default::default(),
            controls: FeelControls::new(panel, &settings),
            floaters: Floaters::new(document),
            page_ms: 0.0,
            shot_gate: Spring::at(1.0),
            gate_ms: None,
        }
    }

    /// Reads the panel's section; returns the address parameters to keep when they changed.
    pub fn read_controls(&mut self) -> Option<Vec<(&'static str, String)>> {
        let settings = self.controls.as_ref()?.read();
        if settings == self.feel.settings() {
            return None;
        }
        self.feel.set_settings(settings);
        Some(feel_query(&settings))
    }

    /// Takes a new read `after` of the battle (`before` the one shown until now, `fresh` its new
    /// feed lines) read at `now_ms`: the beats its effects (`stage`) and numbers make, none
    /// before the rolls deciding them land (`landed`).
    pub fn observe(
        &mut self,
        before: Option<&BattleView>,
        after: &BattleView,
        fresh: &[&FeedLine],
        stage: &mut VfxStage,
        now_ms: f64,
        landed: Landed<'_>,
    ) {
        stage.set_battle(&after.grid);
        let landings = stage.take_landings();
        let Some(before) = before else {
            return;
        };
        let newest = |battle: &BattleView| battle.feed.last().map_or(0, |line| line.seq);
        if newest(after) < newest(before) {
            self.feel.clear();
            self.reactions = Default::default();
            if let Some(floaters) = &mut self.floaters {
                floaters.clear();
            }
            return;
        }
        if before.active != after.active
            && let Some(numbers) = &mut self.floaters
        {
            numbers.finish_group();
        }
        let grid = &after.grid;
        let chest_of = |id: &str| {
            let combatant = after
                .combatants
                .iter()
                .find(|combatant| combatant.id == id)?;
            let base = space_centre(grid, combatant.col, combatant.row, combatant.size);
            Some([
                base[0],
                base[1] + height_m(combatant.size) * CHEST_SHARE,
                base[2],
            ])
        };
        let moved = |then: &CombatantView, now: &CombatantView| {
            let from = space_centre(grid, then.col, then.row, then.size);
            let to = space_centre(grid, now.col, now.row, now.size);
            let (x, z) = (to[0] - from[0], to[2] - from[2]);
            let length = x.hypot(z);
            (length > 1e-3).then(|| [x / length, z / length])
        };
        let rumbles = |family: u32| stage.rumbles(family);
        let context = BeatContext {
            now_ms,
            rumbles: &rumbles,
            chest_of: &chest_of,
            moved: &moved,
            rolls: &after.dice_rolls,
        };
        for beat in beats(
            &before.combatants,
            &after.combatants,
            fresh,
            &landings,
            &context,
        ) {
            if let Some(kick) = beat.kick {
                // A fall waits for the last roll leading to it (the damage); a hit for its own.
                let after_ms = match kick {
                    // Let the physical damage die finish its reveal before the
                    // camera cuts to the casualty. The fall itself starts on time.
                    // Area damage reveals together. A single casualty gets
                    // its insert before the camera starts following the next
                    // actor, while melee keeps its full die reveal.
                    Kick::Death { ref id } if crate::beats::group_target(fresh, id) => {
                        landed.last_ms + crate::beats::AREA_FALL_MS
                    }
                    // Hold the two-shot through ground contact + ~300 ms before cutting
                    // to the casualty insert so collapses are never chopped mid-fall.
                    Kick::Death { .. } => landed.last_ms + 920.,
                    _ => landed.first_ms,
                };
                let at = beat.at_ms.max(after_ms);
                match kick {
                    Kick::Hit { .. } => {
                        self.reactions
                            .schedule(at, landed.first_ms, crate::beats::NUMBER_MS)
                    }
                    Kick::Death { .. } => {
                        // Bridge the damage reveal, the physical collapse and
                        // the delayed close-up, even for the final casualty.
                        let start = landed.last_ms.max(now_ms).min(at);
                        self.reactions.schedule(
                            start,
                            landed.last_ms,
                            at - start + crate::beats::FALL_INSERT_MS,
                        );
                    }
                    _ => {}
                }
                self.feel.add(at, kick);
            }
            let reveal_ms = beat
                .roll_seq
                .and_then(|seq| crate::dice_moment::outcome_at(landed.reveals, seq))
                .unwrap_or(landed.last_ms);
            if beat.number.as_ref().is_some_and(|n| n.kind.is_damage()) {
                self.reactions
                    .schedule(beat.at_ms, reveal_ms, crate::beats::NUMBER_MS);
            }
            if let (Some(number), Some(floaters)) = (beat.number, &mut self.floaters) {
                let colour = number.family.and_then(|family| stage.family_colour(family));
                floaters.add(beat.at_ms, reveal_ms, number, colour);
            }
        }
    }

    /// Moves the stage's clock to the page's clock `page_ms` and plays the kicks it reaches:
    /// the camera settles on the fallen (`director`), the timings go to the effect log (`stage`).
    /// Returns the stage's clock, which figures and effects run on.
    pub fn advance(&mut self, page_ms: f64, director: &mut Director, stage: &mut VfxStage) -> f64 {
        self.page_ms = page_ms;
        let stage_ms = self.feel.advance(page_ms);
        for id in self.feel.take_fallen() {
            director.beat(&id, stage_ms, DEATH_BEAT_S);
            self.reactions
                .schedule(stage_ms, page_ms, crate::beats::FALL_INSERT_MS);
        }
        let events = self.feel.take_log();
        for event in &events {
            let phase = if event.start { "start" } else { "end" };
            web_sys::console::info_1(&JsValue::from_str(&format!(
                "BATTLE feel {phase} kick={} part={} at_ms={:.0} duration_ms={:.0} trauma={:.2}",
                event.kick, event.part, event.at_ms, event.duration_ms, event.trauma
            )));
        }
        stage.record_feel(events, LogClock::Play);
        stage_ms
    }

    pub fn reacting(&mut self) -> bool {
        self.reactions.active(self.feel.stage_ms(), self.page_ms)
    }

    /// A blow or spell by or against a modelled figure, from chest point `from` to `to`: unless
    /// the follow already `framed` the pair (`follow::Subject::TwoShot`), the camera eases in low
    /// on the two from `start_ms` (the stage's clock) and holds until `blow_ms` and a beat after;
    /// a `critical` one slows to a slow-motion beat as it lands.
    pub fn two_shot(
        &mut self,
        (from, to): ([f32; 3], [f32; 3]),
        (start_ms, blow_ms): (f64, f64),
        critical: bool,
        framed: bool,
    ) {
        if !framed {
            let hold_ms = (blow_ms - start_ms).max(0.0) + TWO_SHOT_AFTER_MS;
            self.feel.add(start_ms, Kick::TwoShot { from, to, hold_ms });
        }
        if critical {
            self.feel.add(blow_ms, Kick::SlowMotion);
        }
    }

    /// `frame` moved by the camera's feel; `clear` when nothing holds the screen (the opening or a
    /// finisher; a dice moment's tray sits in a corner, clear of a two-shot), else a two-shot
    /// glides out of their way.
    pub fn film(&mut self, frame: CameraFrame, clear: bool, directed: bool) -> CameraFrame {
        let elapsed_s = self
            .gate_ms
            .replace(self.page_ms)
            .map_or(0.0, |last| ((self.page_ms - last) / 1000.0) as f32)
            .clamp(0.0, 0.1);
        let open = if clear { 1.0 } else { 0.0 };
        let gate = self
            .shot_gate
            .step(open, SHOT_GATE_GLIDE_S, elapsed_s)
            .clamp(0.0, 1.0);
        frame.felt(&self.feel.feel(self.page_ms).for_camera(directed, gate))
    }

    /// `grade` with the death beat's colour taken out.
    pub fn grade(&self, grade: &GradeSettings) -> GradeSettings {
        let grey = self.feel.feel(self.page_ms).desaturate;
        GradeSettings {
            saturation: grade.saturation * (1.0 - grey),
            vibrance: grade.vibrance * (1.0 - grey),
            exposure_ev: grade.exposure_ev + DEATH_LIFT_EV * grey,
            ..*grade
        }
    }

    /// Places the floating numbers as `camera` sees them on a page `css` wide and high, at the
    /// stage's clock `stage_ms`.
    pub fn place(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        stage_ms: f64,
        occupied: &[[f32; 4]],
        reaction: impl Fn(&str) -> Option<([f32; 3], bool)>,
    ) {
        if let Some(floaters) = &mut self.floaters {
            floaters.place(camera, css, stage_ms, self.page_ms, occupied, reaction);
        }
    }
}
