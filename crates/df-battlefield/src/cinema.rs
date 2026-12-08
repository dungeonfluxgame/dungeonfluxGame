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
use crate::feel::{CameraFeel, FeelSettings};
use crate::figures::height_m;
use crate::floaters::Floaters;
use crate::look::{FEEL_HIT_STOP_RANGE_MS, FEEL_INTENSITY_RANGE, feel_query};
use crate::motion::space_centre;
use crate::vfx_stage::VfxStage;
use crate::wire::{BattleView, CombatantView, FeedLine, GradeSettings};

/// How long the camera settles on a fallen combatant, in seconds.
const DEATH_BEAT_S: f32 = 1.8;
/// A number with nothing landing to place it starts this high up its combatant, as a share of
/// its height.
const CHEST_SHARE: f32 = 0.6;
/// How much a death beat darkens the picture at its height, in stops.
const DEATH_DARKEN_EV: f32 = 0.25;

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
    controls: Option<FeelControls>,
    floaters: Option<Floaters>,
    /// The page's clock on the last advance.
    page_ms: f64,
}

impl Cinema {
    pub fn new(document: &Document, panel: &mut ControlPanel, settings: FeelSettings) -> Self {
        Self {
            feel: CameraFeel::new(settings),
            controls: FeelControls::new(panel, &settings),
            floaters: Floaters::new(document),
            page_ms: 0.0,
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
    /// feed lines) read at `now_ms`: the beats its effects (`stage`) and numbers make.
    pub fn observe(
        &mut self,
        before: Option<&BattleView>,
        after: &BattleView,
        fresh: &[&FeedLine],
        stage: &mut VfxStage,
        now_ms: f64,
    ) {
        stage.set_battle(after.active.as_deref(), &after.grid);
        let landings = stage.take_landings();
        let Some(before) = before else {
            return;
        };
        let newest = |battle: &BattleView| battle.feed.last().map_or(0, |line| line.seq);
        if newest(after) < newest(before) {
            self.feel.clear();
            if let Some(floaters) = &mut self.floaters {
                floaters.clear();
            }
            return;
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
        };
        for beat in beats(
            &before.combatants,
            &after.combatants,
            fresh,
            &landings,
            &context,
        ) {
            if let Some(kick) = beat.kick {
                self.feel.add(beat.at_ms, kick);
            }
            if let (Some(number), Some(floaters)) = (beat.number, &mut self.floaters) {
                let colour = number.family.and_then(|family| stage.family_colour(family));
                floaters.add(beat.at_ms, number, colour);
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
        }
        let events = self.feel.take_log();
        for event in &events {
            let phase = if event.start { "start" } else { "end" };
            web_sys::console::info_1(&JsValue::from_str(&format!(
                "BATTLE feel {phase} kick={} part={} at_ms={:.0} duration_ms={:.0} trauma={:.2}",
                event.kick, event.part, event.at_ms, event.duration_ms, event.trauma
            )));
        }
        stage.record_feel(events);
        stage_ms
    }

    /// `frame` moved by the camera's feel.
    pub fn film(&self, frame: CameraFrame) -> CameraFrame {
        frame.felt(&self.feel.feel(self.page_ms))
    }

    /// `grade` with the death beat's colour taken out.
    pub fn grade(&self, grade: &GradeSettings) -> GradeSettings {
        let grey = self.feel.feel(self.page_ms).desaturate;
        GradeSettings {
            saturation: grade.saturation * (1.0 - grey),
            vibrance: grade.vibrance * (1.0 - grey),
            exposure_ev: grade.exposure_ev - DEATH_DARKEN_EV * grey,
            ..*grade
        }
    }

    /// Places the floating numbers as `camera` sees them on a page `css` wide and high, at the
    /// stage's clock `stage_ms`.
    pub fn place(&mut self, camera: &CameraFrame, css: (f32, f32), stage_ms: f64) {
        if let Some(floaters) = &mut self.floaters {
            floaters.place(camera, css, stage_ms);
        }
    }
}
