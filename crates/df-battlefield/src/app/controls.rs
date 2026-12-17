//! Developer settings panel sections (camera follow, tilt-shift, colour grade, motion blur),
//! URL query-parameter persistence, and look-URL clipboard copy.

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{UrlSearchParams, Window};

use crate::controls::{Button, Choice, ControlPanel, Slider, Toggle};
use crate::grade;
use crate::look::{grade_query, shutter_query, tilt_query};
use crate::pacing::FrameLock;
use crate::post::PatinaControls;
use crate::shutter::{self, ShutterSettings};
use crate::wire::{FollowSettings, GradeSettings, TiltShiftSettings, Tonemap};

use super::{App, INTRO_PARAMETER, LOCK_PARAMETER, RESOLUTION_PARAMETER};

/// The camera section of the settings panel.
pub(super) struct CameraControls {
    pub(super) follow: Toggle,
    pub(super) rear: Toggle,
    glide: Slider,
    resume: Slider,
    margin: Slider,
}

impl CameraControls {
    pub(super) fn new(panel: &mut ControlPanel, settings: FollowSettings) -> Option<Self> {
        let section = panel.section("Camera")?;
        Some(Self {
            follow: panel.toggle(&section, "Follow (V)", settings.enabled)?,
            rear: panel.toggle(&section, "Rear WASD (B)", false)?,
            glide: panel.slider(&section, "Glide s", (0.2, 2.5, 0.05), 2, settings.glide_s)?,
            resume: panel.slider(&section, "Resume s", (1.0, 15.0, 0.5), 1, settings.resume_s)?,
            margin: panel.slider(&section, "Margin m", (0.0, 8.0, 0.25), 2, settings.margin_m)?,
        })
    }

    pub(super) fn read(&self) -> FollowSettings {
        FollowSettings {
            enabled: self.follow.on(),
            glide_s: self.glide.value(),
            resume_s: self.resume.value(),
            margin_m: self.margin.value(),
        }
    }

    pub(super) fn show(&self, settings: FollowSettings) {
        self.follow.set(settings.enabled);
        self.glide.set(settings.glide_s);
        self.resume.set(settings.resume_s);
        self.margin.set(settings.margin_m);
    }
}

/// The tilt-shift section of the settings panel.
pub(super) struct TiltControls {
    pub(super) lens: Toggle,
    pub(super) aperture: Slider,
    pub(super) enabled: Toggle,
    centre: Slider,
    height: Slider,
    feather: Slider,
    blur: Slider,
    angle: Slider,
    auto_focus: Toggle,
    /// On, the band spans the figures and every figure stays sharp (`focus`); off, the fixed
    /// screen band of the settings above.
    pub(super) figures: Toggle,
}

impl TiltControls {
    pub(super) fn new(panel: &mut ControlPanel, look: &TiltShiftSettings) -> Option<Self> {
        let focus = panel.section("Camera focus")?;
        let lens = panel.toggle(&focus, "Lens depth of field", true)?;
        let aperture = panel.slider(&focus, "Aperture f/ (0 auto)", (0.0, 16.0, 0.25), 2, 0.0)?;
        let section = panel.section("Tilt-shift")?;
        Some(Self {
            lens,
            aperture,
            enabled: panel.toggle(&section, "On (T)", look.enabled)?,
            centre: panel.slider(&section, "Centre", (0.0, 1.0, 0.01), 2, look.centre)?,
            height: panel.slider(&section, "Band", (0.0, 0.8, 0.01), 2, look.height)?,
            feather: panel.slider(&section, "Feather", (0.0, 0.6, 0.01), 2, look.feather)?,
            blur: panel.slider(&section, "Blur px", (0.0, 40.0, 0.5), 1, look.blur_px)?,
            angle: panel.slider(&section, "Angle", (-60.0, 60.0, 1.0), 0, look.angle_deg)?,
            auto_focus: panel.toggle(&section, "Auto focus", look.auto_focus)?,
            figures: panel.toggle(&section, "Focus on the figures", true)?,
        })
    }

    pub(super) fn read(&self) -> TiltShiftSettings {
        TiltShiftSettings {
            enabled: self.enabled.on(),
            centre: self.centre.value(),
            height: self.height.value(),
            feather: self.feather.value(),
            blur_px: self.blur.value(),
            angle_deg: self.angle.value(),
            auto_focus: self.auto_focus.on(),
        }
    }
}

/// The choice of `presets` (key and label) that heads a panel section, with a last "Custom"
/// option for values no preset has.
struct PresetChoice {
    choice: Choice,
    /// The key shown when the values were last read.
    shown: String,
}

/// The preset choice's key for values no preset has.
const CUSTOM: &str = "custom";

impl PresetChoice {
    pub(super) fn new(
        panel: &mut ControlPanel,
        section: &web_sys::Element,
        presets: &[(&str, &str)],
        shown: &str,
    ) -> Option<Self> {
        let mut options = presets.to_vec();
        options.push((CUSTOM, "Custom"));
        Some(Self {
            choice: panel.choice(section, "Preset", &options, shown)?,
            shown: shown.to_owned(),
        })
    }

    /// The preset picked since the values were last read, if one was.
    fn picked(&self) -> Option<String> {
        let key = self.choice.value();
        (key != self.shown && key != CUSTOM).then_some(key)
    }

    /// Shows `key` (a preset's, or `CUSTOM`).
    pub(super) fn show(&mut self, key: &str) {
        self.choice.set(key);
        self.shown = key.to_owned();
    }
}

/// The key of the first of `presets` whose values `matches`, or `CUSTOM`.
fn preset_key<'a>(presets: &[(&'a str, &str)], matches: impl Fn(&str) -> bool) -> &'a str {
    presets
        .iter()
        .map(|(key, _)| *key)
        .find(|key| matches(key))
        .unwrap_or(CUSTOM)
}

/// Three sliders, one per colour channel.
type Channels = [Slider; 3];

/// Sliders for `label`'s red, green and blue from `range.0` to `range.1` in steps of `range.2`,
/// showing `decimals` places, at `values`.
fn channels(
    panel: &mut ControlPanel,
    section: &web_sys::Element,
    label: &str,
    range: (f32, f32, f32),
    decimals: usize,
    values: [f32; 3],
) -> Option<Channels> {
    let mut sliders = Vec::with_capacity(3);
    for (name, value) in ["R", "G", "B"].iter().zip(values) {
        let label = format!("{label} {name}");
        sliders.push(panel.slider(section, &label, range, decimals, value)?);
    }
    sliders.try_into().ok()
}

/// The colour-grade section of the settings panel (K opens and closes it).
pub(super) struct GradeControls {
    pub(super) section: web_sys::Element,
    preset: PresetChoice,
    pub(super) film_stock: Choice,
    pub(super) film_mix: Slider,
    exposure: Slider,
    temperature: Slider,
    tint: Slider,
    contrast: Slider,
    saturation: Slider,
    vibrance: Slider,
    tonemap: Choice,
    lift: Channels,
    gamma: Channels,
    gain: Channels,
    vignette: Slider,
    shadows: Channels,
    highlights: Channels,
    balance: Slider,
    pub(super) copy: Button,
}

impl GradeControls {
    pub(super) fn new(
        panel: &mut ControlPanel,
        grade: &GradeSettings,
        print: crate::look::FilmPrint,
    ) -> Option<Self> {
        let section = panel.section("Colour grade (K)")?;
        let film_stock = panel.choice(
            &section,
            "Film stock",
            &[("desert", "Desert 65 mm"), ("fantasy", "High fantasy")],
            print.stock(),
        )?;
        let film_mix = panel.slider(&section, "Film mix", (0., 1., 0.01), 2, print.strength)?;
        let shown = preset_key(&grade::PRESETS, |key| {
            grade::preset(key).as_ref() == Some(grade)
        });
        let preset = PresetChoice::new(panel, &section, &grade::PRESETS, shown)?;
        let tonemaps: Vec<(&str, &str)> = Tonemap::ALL
            .iter()
            .map(|tonemap| (tonemap.key(), tonemap.label()))
            .collect();
        // Made in the order they are shown.
        let exposure = panel.slider(
            &section,
            "Exposure EV",
            (-3.0, 3.0, 0.05),
            2,
            grade.exposure_ev,
        )?;
        let temperature = panel.slider(
            &section,
            "Temperature",
            (-100.0, 100.0, 1.0),
            0,
            grade.temperature,
        )?;
        let tint = panel.slider(&section, "Tint", (-100.0, 100.0, 1.0), 0, grade.tint)?;
        let contrast = panel.slider(&section, "Contrast", (0.5, 2.0, 0.01), 2, grade.contrast)?;
        let saturation = panel.slider(
            &section,
            "Saturation",
            (0.0, 2.0, 0.01),
            2,
            grade.saturation,
        )?;
        let vibrance = panel.slider(&section, "Vibrance", (-1.0, 1.0, 0.01), 2, grade.vibrance)?;
        let tonemap = panel.choice(&section, "Tonemap", &tonemaps, grade.tonemap.key())?;
        let lift = channels(panel, &section, "Lift", (-0.2, 0.2, 0.002), 3, grade.lift)?;
        let gamma = channels(panel, &section, "Gamma", (0.5, 2.0, 0.01), 2, grade.gamma)?;
        let gain = channels(panel, &section, "Gain", (0.5, 1.5, 0.01), 2, grade.gain)?;
        let vignette = panel.slider(&section, "Vignette", (0.0, 1.0, 0.01), 2, grade.vignette)?;
        let shadows = channels(
            panel,
            &section,
            "Shadows",
            (0.5, 1.5, 0.01),
            2,
            grade.split_shadows,
        )?;
        let highlights = channels(
            panel,
            &section,
            "Highlights",
            (0.5, 1.5, 0.01),
            2,
            grade.split_highlights,
        )?;
        let balance = panel.slider(
            &section,
            "Split balance",
            (-1.0, 1.0, 0.01),
            2,
            grade.split_balance,
        )?;
        Some(Self {
            film_stock,
            film_mix,
            exposure,
            temperature,
            tint,
            contrast,
            saturation,
            vibrance,
            tonemap,
            lift,
            gamma,
            gain,
            vignette,
            shadows,
            highlights,
            balance,
            copy: panel.button(&section, "Copy look as URL")?,
            preset,
            section,
        })
    }

    /// The grade the controls show; a preset picked since the last read sets them all first.
    pub(super) fn read(&mut self) -> GradeSettings {
        if let Some(grade) = self.preset.picked().and_then(|key| grade::preset(&key)) {
            self.show(&grade);
        }
        let values = |channels: &Channels| channels.each_ref().map(Slider::value);
        let grade = GradeSettings {
            exposure_ev: self.exposure.value(),
            temperature: self.temperature.value(),
            tint: self.tint.value(),
            contrast: self.contrast.value(),
            saturation: self.saturation.value(),
            vibrance: self.vibrance.value(),
            lift: values(&self.lift),
            gamma: values(&self.gamma),
            gain: values(&self.gain),
            tonemap: Tonemap::from_key(&self.tonemap.value()).unwrap_or_default(),
            vignette: self.vignette.value(),
            split_shadows: values(&self.shadows),
            split_highlights: values(&self.highlights),
            split_balance: self.balance.value(),
        };
        let key = preset_key(&grade::PRESETS, |key| grade::preset(key) == Some(grade));
        self.preset.show(key);
        grade
    }

    pub(super) fn show(&self, grade: &GradeSettings) {
        let show = |channels: &Channels, values: [f32; 3]| {
            for (slider, value) in channels.iter().zip(values) {
                slider.set(value);
            }
        };
        self.exposure.set(grade.exposure_ev);
        self.temperature.set(grade.temperature);
        self.tint.set(grade.tint);
        self.contrast.set(grade.contrast);
        self.saturation.set(grade.saturation);
        self.vibrance.set(grade.vibrance);
        self.tonemap.set(grade.tonemap.key());
        show(&self.lift, grade.lift);
        show(&self.gamma, grade.gamma);
        show(&self.gain, grade.gain);
        self.vignette.set(grade.vignette);
        show(&self.shadows, grade.split_shadows);
        show(&self.highlights, grade.split_highlights);
        self.balance.set(grade.split_balance);
    }
}

/// The motion-blur section of the settings panel.
pub(super) struct ShutterControls {
    #[allow(dead_code)]
    section: web_sys::Element,
    preset: PresetChoice,
    enabled: Toggle,
    angle: Slider,
    samples: Slider,
    show_velocity: Toggle,
}

impl ShutterControls {
    pub(super) fn new(panel: &mut ControlPanel, settings: &ShutterSettings) -> Option<Self> {
        let section = panel.section("Motion blur (M)")?;
        let shown = preset_key(&shutter::PRESETS, |key| {
            shutter::preset(key).as_ref() == Some(settings)
        });
        Some(Self {
            preset: PresetChoice::new(panel, &section, &shutter::PRESETS, shown)?,
            enabled: panel.toggle(&section, "On", settings.enabled)?,
            angle: panel.slider(
                &section,
                "Shutter angle",
                (0.0, 360.0, 5.0),
                0,
                settings.angle_deg,
            )?,
            samples: panel.slider(
                &section,
                "Samples",
                (4.0, shutter::MAX_SAMPLES as f32, 1.0),
                0,
                settings.samples as f32,
            )?,
            show_velocity: panel.toggle(&section, "Velocity view", settings.show_velocity)?,
            section,
        })
    }

    /// The motion blur the controls show; a preset picked since the last read sets them first.
    pub(super) fn read(&mut self) -> ShutterSettings {
        if let Some(settings) = self.preset.picked().and_then(|key| shutter::preset(&key)) {
            self.enabled.set(settings.enabled);
            self.angle.set(settings.angle_deg);
            self.samples.set(settings.samples as f32);
            self.show_velocity.set(settings.show_velocity);
        }
        let settings = ShutterSettings {
            enabled: self.enabled.on(),
            angle_deg: self.angle.value(),
            samples: self.samples.value().round() as u32,
            show_velocity: self.show_velocity.on(),
        };
        let key = preset_key(&shutter::PRESETS, |key| {
            shutter::preset(key) == Some(settings)
        });
        self.preset.show(key);
        settings
    }
}

impl App {
    /// Reads any changed developer panel controls and syncs them to subsystems and URL state.
    pub(super) fn read_panel_controls(&mut self, now_ms: f64) {
        if self.controls.take_changed() {
            self.models.read_controls();
            if let Some(on) = self.intro_toggle.as_ref().map(Toggle::on)
                && on != self.intro.enabled()
            {
                self.intro.set_enabled(
                    on,
                    now_ms,
                    &mut self.director,
                    &self.ladder,
                    &mut self.dice,
                );
                remember(
                    &self.window,
                    &[(INTRO_PARAMETER, if on { "1" } else { "0" }.to_owned())],
                );
            }
            let rear_wanted = self
                .camera_controls
                .as_ref()
                .map(|controls| controls.rear.on());
            if let Some(controls) = &self.camera_controls {
                self.director.set_settings(controls.read(), self.camera_ms);
            }
            if let Some(wanted) = rear_wanted
                && wanted != self.rear.active
            {
                let now_ms = self.now_ms();
                self.toggle_rear_control(now_ms);
            }
            if let Some(controls) = &self.tilt_controls {
                self.tilt_figures = controls.figures.on();
                let tilt = controls.read();
                if tilt != self.tilt {
                    self.tilt_override = true;
                    self.tilt = tilt;
                    remember(&self.window, &tilt_query(&tilt));
                }
            }
            if let Some(controls) = &mut self.grade_controls {
                let print = crate::look::FilmPrint {
                    fantasy: controls.film_stock.value() == "fantasy",
                    strength: controls.film_mix.value(),
                };
                if print != self.print {
                    self.print = print;
                    self.post.set_film(print.strength, print.fantasy);
                    remember(&self.window, &print.query());
                }
                let grade = controls.read();
                if grade != self.grade {
                    self.grade = grade;
                    remember(&self.window, &grade_query(&grade));
                }
            }
            self.post.read_edges();
            if let Some(controls) = &mut self.shutter_controls {
                let settings = controls.read();
                if settings != self.shutter {
                    self.shutter = settings;
                    remember(&self.window, &shutter_query(&settings));
                }
            }
            if let Some(pairs) = self.cinema.read_controls() {
                remember(&self.window, &pairs);
            }
            if let Some(patina) = self.patina_controls.as_ref().map(PatinaControls::read)
                && patina != self.patina
            {
                self.set_patina(patina, now_ms);
            }
        }
        if self
            .grade_controls
            .as_ref()
            .is_some_and(|controls| controls.copy.take_pressed())
        {
            self.copy_look();
        }
    }

    /// Copies the page address, which holds the whole look, to the clipboard, and says so on the
    /// grade's copy button.
    fn copy_look(&self) {
        let (Ok(address), Some(button)) = (
            self.window.location().href(),
            self.grade_controls
                .as_ref()
                .map(|controls| controls.copy.clone()),
        ) else {
            return;
        };
        let written = self.window.navigator().clipboard().write_text(&address);
        spawn_local(async move {
            let (label, outcome) = match JsFuture::from(written).await {
                Ok(_) => ("Copied", "copied"),
                Err(_) => ("Copy refused: use the address bar", "refused"),
            };
            button.set_label(label);
            web_sys::console::info_1(&JsValue::from_str(&format!(
                "BATTLE look copy {outcome} address={address}"
            )));
        });
    }

    pub(super) fn set_lock(&mut self, lock: FrameLock) {
        self.pacer.set_lock(lock);
        self.perf.show_lock(lock);
        let _ = self.canvas.set_attribute("data-fps-lock", lock.key());
        remember_lock(&self.window, lock);
    }

    pub(super) fn set_render_resolution(
        &mut self,
        resolution: Option<crate::battle_cast::RenderResolution>,
    ) {
        self.render_resolution = resolution;
        let _ = self.canvas.set_attribute(
            "data-render-res",
            resolution.map_or("auto", |res| res.key()),
        );
        if let Some(res) = resolution {
            remember(
                &self.window,
                &[(RESOLUTION_PARAMETER, res.key().to_owned())],
            );
        } else {
            forget_param(&self.window, RESOLUTION_PARAMETER);
        }
    }
}

/// Removes `key` from the page address query string, leaving the rest unchanged.
fn forget_param(window: &Window, key: &str) {
    let location = window.location();
    let Some(query) = location
        .search()
        .ok()
        .and_then(|search| UrlSearchParams::new_with_str(&search).ok())
    else {
        return;
    };
    query.delete(key);
    let qs = String::from(query.to_string());
    let address = if qs.is_empty() {
        location.pathname().unwrap_or_else(|_| "/".to_owned())
    } else {
        format!("?{qs}")
    };
    if let Ok(history) = window.history() {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&address));
    }
}

/// Keeps `lock` in the page address (`?fps=`), so a reload keeps it; the level stays as it is.
fn remember_lock(window: &Window, lock: FrameLock) {
    remember(window, &[(LOCK_PARAMETER, lock.key().to_owned())]);
}

/// Sets `pairs` in the page address, so a reload or a shared link keeps them; the rest of the
/// address stays as it is.
pub(super) fn remember(window: &Window, pairs: &[(&str, String)]) {
    let location = window.location();
    let Some(query) = location
        .search()
        .ok()
        .and_then(|search| UrlSearchParams::new_with_str(&search).ok())
    else {
        return;
    };
    for (key, value) in pairs {
        query.set(key, value);
    }
    let address = format!("?{}", String::from(query.to_string()));
    if let Ok(history) = window.history() {
        // A refused address change only means a reload forgets the setting.
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&address));
    }
}

/// Opens a closed panel `section`, or closes an open one.
pub(super) fn toggle_open(section: &web_sys::Element) {
    // A refused attribute change leaves the section as it was.
    let _ = section.toggle_attribute("open");
}
