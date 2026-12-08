//! The sound mixer panel on the TV page (the settings panel's "Sound" section): a fader strip for
//! the master and each bus (level in dB, mute, solo, and its readout: momentary and short-term
//! loudness in LUFS, peak in dBFS), a canvas with every bus's meter, the chosen source's waveform
//! and its spectrum over the master's, the balance of the ambience and the music under the
//! effects' loudest moments, and "Save mix", which writes the faders into the scene's manifest.
//! The meters read Web Audio analysers ([`Tap`]) and count only while the section is open.
use wasm_bindgen::JsCast;
use web_sys::{
    AnalyserNode, AudioContext, AudioNode, BiquadFilterNode, BiquadFilterType,
    CanvasRenderingContext2d, Document, Element, HtmlCanvasElement, HtmlElement, HtmlInputElement,
};

use crate::audio::Bus;
use crate::audio_levels::{Levels, mean_square, peak, under};
use crate::controls::{Button, Choice, ControlPanel};
use crate::hud::element;
use crate::wire::AudioMix;

/// The analysers' window, in samples.
const WINDOW: u32 = 2048;
/// The K-weighting's high shelf and high pass (BS.1770), as Web Audio biquads approximate them.
const K_SHELF_HZ: f32 = 1_681.974;
const K_SHELF_DB: f32 = 3.999_843_8;
const K_HIGH_PASS_HZ: f32 = 38.135_47;
const K_HIGH_PASS_Q: f32 = 0.500_327;
/// How often the readouts' text changes, in milliseconds.
const TEXT_EVERY_MS: f64 = 250.0;
/// The fader step, in dB.
const FADER_STEP_DB: f32 = 0.5;
/// The canvas's drawing size (twice its CSS size, for a sharp TV).
const CANVAS_WIDTH: u32 = 560;
const CANVAS_HEIGHT: u32 = 400;
/// The meters' range, in dB.
const METER_FLOOR_DB: f64 = -60.0;
/// The spectrum's range, in dB, and its frequencies, in Hz.
const SPECTRUM_FLOOR_DB: f32 = -110.0;
const SPECTRUM_TOP_DB: f32 = -10.0;
const SPECTRUM_LOW_HZ: f32 = 20.0;
const SPECTRUM_HIGH_HZ: f32 = 20_000.0;
/// The ambience's aimed distance under the effects' loudest moments, in dB.
const AMBIENCE_AIM_DB: (f64, f64) = (14.0, 18.0);
/// The house colours on the canvas.
const INK: &str = "#0b1220";
const RULE: &str = "#c6a36b33";
const LABEL: &str = "#d9cbb0";
const BRASS: &str = "#c6a36b";
const BRASS_HI: &str = "#f1d9a0";
const HOT: &str = "#e0554f";
const COOL: &str = "#7fa6d9";

/// The analysers on one point of the mix: the signal itself (waveform, spectrum, peak) and its
/// K-weighted left and right channels (loudness).
pub struct Tap {
    scope: AnalyserNode,
    left: AnalyserNode,
    right: AnalyserNode,
    _weighting: (BiquadFilterNode, BiquadFilterNode),
}

impl Tap {
    /// Analysers fed by `from`; they feed nothing.
    pub fn new(context: &AudioContext, from: &AudioNode) -> Option<Self> {
        let scope = analyser(context)?;
        from.connect_with_audio_node(&scope).ok()?;
        let shelf = context.create_biquad_filter().ok()?;
        shelf.set_type(BiquadFilterType::Highshelf);
        shelf.frequency().set_value(K_SHELF_HZ);
        shelf.gain().set_value(K_SHELF_DB);
        let high_pass = context.create_biquad_filter().ok()?;
        high_pass.set_type(BiquadFilterType::Highpass);
        high_pass.frequency().set_value(K_HIGH_PASS_HZ);
        high_pass.q().set_value(K_HIGH_PASS_Q);
        from.connect_with_audio_node(&shelf).ok()?;
        shelf.connect_with_audio_node(&high_pass).ok()?;
        let splitter = context
            .create_channel_splitter_with_number_of_outputs(2)
            .ok()?;
        high_pass.connect_with_audio_node(&splitter).ok()?;
        let (left, right) = (analyser(context)?, analyser(context)?);
        splitter.connect_with_audio_node_and_output(&left, 0).ok()?;
        splitter
            .connect_with_audio_node_and_output(&right, 1)
            .ok()?;
        Some(Self {
            scope,
            left,
            right,
            _weighting: (shelf, high_pass),
        })
    }
}

fn analyser(context: &AudioContext) -> Option<AnalyserNode> {
    let analyser = context.create_analyser().ok()?;
    analyser.set_fft_size(WINDOW);
    analyser.set_smoothing_time_constant(0.6);
    Some(analyser)
}

/// One fader strip: the master's (`bus` none) or a bus's.
struct Strip {
    bus: Option<Bus>,
    fader: HtmlInputElement,
    value: HtmlElement,
    mute: Option<HtmlInputElement>,
    solo: Option<HtmlInputElement>,
    readout: HtmlElement,
    levels: Levels,
    shown_db: f32,
}

impl Strip {
    fn level_db(&self) -> f32 {
        self.fader.value_as_number() as f32
    }

    fn checked(input: Option<&HtmlInputElement>) -> bool {
        input.is_some_and(HtmlInputElement::checked)
    }
}

/// The "Sound" section's mixer.
pub struct MixerPanel {
    section: Element,
    strips: Vec<Strip>,
    scope: Choice,
    save: Button,
    canvas: CanvasRenderingContext2d,
    balance: HtmlElement,
    status: HtmlElement,
    samples: Vec<f32>,
    spectrum: Vec<f32>,
    master_spectrum: Vec<f32>,
    /// The context's sample rate, which places the spectrum's bins.
    sample_rate: f32,
    text_ms: f64,
}

impl MixerPanel {
    /// The mixer in `section` of `panel`, its faders at `mix`.
    pub fn new(
        document: &Document,
        panel: &mut ControlPanel,
        section: &Element,
        mix: &AudioMix,
    ) -> Option<Self> {
        section.set_class_name("mix");
        let mut strips = Vec::with_capacity(Bus::ALL.len() + 1);
        let buses = std::iter::once(None).chain(Bus::ALL.into_iter().map(Some));
        for (bus, level_db) in buses.zip(mix.levels()) {
            strips.push(strip(document, section, bus, level_db)?);
        }
        let mut options = vec![("master", "Master")];
        options.extend(Bus::ALL.iter().map(|bus| (bus.key(), bus.label())));
        let scope = panel.choice(section, "Scope", &options, "master")?;
        let canvas: HtmlCanvasElement = document.create_element("canvas").ok()?.dyn_into().ok()?;
        canvas.set_class_name("mix-scope");
        canvas.set_width(CANVAS_WIDTH);
        canvas.set_height(CANVAS_HEIGHT);
        section.append_child(&canvas).ok()?;
        let context: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
        let balance = element(document, "div", "mix-balance")?;
        section.append_child(&balance).ok()?;
        let save = panel.button(section, "Save mix to the scene")?;
        let status = element(document, "div", "mix-status")?;
        section.append_child(&status).ok()?;
        Some(Self {
            section: section.clone(),
            strips,
            scope,
            save,
            canvas: context,
            balance,
            status,
            samples: vec![0.0; WINDOW as usize],
            spectrum: vec![0.0; WINDOW as usize / 2],
            master_spectrum: vec![0.0; WINDOW as usize / 2],
            sample_rate: 48_000.0,
            text_ms: 0.0,
        })
    }

    /// Sets the faders to `mix` (a scene's own).
    pub fn set_mix(&mut self, mix: &AudioMix) {
        for (strip, level_db) in self.strips.iter_mut().zip(mix.levels()) {
            strip.fader.set_value_as_number(f64::from(level_db));
        }
    }

    /// The faders' mix, each level on its step.
    pub fn mix(&self) -> AudioMix {
        let mut levels = [0.0; 6];
        for (level, strip) in levels.iter_mut().zip(&self.strips) {
            *level = (strip.level_db() / FADER_STEP_DB).round() * FADER_STEP_DB;
        }
        AudioMix::from_levels(levels)
    }

    /// Each strip's gain now, the master's first then the buses' in [`Bus::ALL`] order: its
    /// fader, silenced when muted or when another bus is soloed.
    pub fn gains(&self) -> Vec<(Option<Bus>, f32)> {
        let soloing = self
            .strips
            .iter()
            .any(|strip| Strip::checked(strip.solo.as_ref()));
        self.strips
            .iter()
            .map(|strip| {
                let silenced = Strip::checked(strip.mute.as_ref())
                    || (soloing && strip.bus.is_some() && !Strip::checked(strip.solo.as_ref()));
                let level_db = strip.level_db();
                let gain = if silenced || level_db <= AudioMix::SILENT_DB {
                    0.0
                } else {
                    10f32.powf(level_db / 20.0)
                };
                (strip.bus, gain)
            })
            .collect()
    }

    /// Whether "Save mix" was pressed since the last look.
    pub fn take_save(&self) -> bool {
        self.save.take_pressed()
    }

    /// The line under the save button.
    pub fn status(&self) -> HtmlElement {
        self.status.clone()
    }

    /// One frame at `now_ms`: the faders' numbers and, while the section is open, the meters read
    /// off `taps` (the master's first, then the buses' in [`Bus::ALL`] order, in a context of
    /// `sample_rate`) and drawn.
    pub fn frame(&mut self, now_ms: f64, taps: &[&Tap], sample_rate: f32) {
        self.sample_rate = sample_rate;
        for strip in &mut self.strips {
            let level_db = strip.level_db();
            if level_db != strip.shown_db {
                strip.shown_db = level_db;
                strip.value.set_text_content(Some(&fader_text(level_db)));
            }
        }
        if !self.section.has_attribute("open") {
            return;
        }
        for (strip, tap) in self.strips.iter_mut().zip(taps) {
            tap.left.get_float_time_domain_data(&mut self.samples);
            let left = mean_square(&self.samples);
            tap.right.get_float_time_domain_data(&mut self.samples);
            let right = mean_square(&self.samples);
            tap.scope.get_float_time_domain_data(&mut self.samples);
            strip.levels.add(now_ms, left + right, peak(&self.samples));
        }
        let chosen = self.scope.value();
        let index = self
            .strips
            .iter()
            .position(|strip| strip.bus.map_or("master", Bus::key) == chosen)
            .unwrap_or(0);
        if let (Some(tap), Some(master)) = (taps.get(index), taps.first()) {
            tap.scope.get_float_time_domain_data(&mut self.samples);
            tap.scope.get_float_frequency_data(&mut self.spectrum);
            master
                .scope
                .get_float_frequency_data(&mut self.master_spectrum);
        }
        self.draw(now_ms, index);
        if now_ms - self.text_ms >= TEXT_EVERY_MS {
            self.text_ms = now_ms;
            self.write(now_ms);
        }
    }

    /// The readouts and the balance line.
    fn write(&self, now_ms: f64) {
        for strip in &self.strips {
            let text = format!(
                "M {} · S {} LUFS · pk {}",
                reading(strip.levels.momentary(now_ms)),
                reading(strip.levels.short_term(now_ms)),
                reading(strip.levels.peak_db()),
            );
            strip.readout.set_text_content(Some(&text));
        }
        let of = |bus: Bus| self.strips.iter().find(|strip| strip.bus == Some(bus));
        let effects = of(Bus::Sfx).and_then(|strip| strip.levels.loudest_moment());
        let steady = |bus: Bus| of(bus).and_then(|strip| strip.levels.short_term(now_ms));
        let ambience = under(effects, steady(Bus::Ambience));
        let music = under(effects, steady(Bus::Music));
        let aim = match ambience {
            Some(gap) if gap < AMBIENCE_AIM_DB.0 => " (too loud)",
            Some(gap) if gap > AMBIENCE_AIM_DB.1 => " (too quiet)",
            Some(_) => " (in aim)",
            None => "",
        };
        let text = format!(
            "Under the effects' loudest moment (20 s): ambience {}{aim}, aim {}–{} · music {}",
            gap_text(ambience),
            AMBIENCE_AIM_DB.0,
            AMBIENCE_AIM_DB.1,
            gap_text(music),
        );
        self.balance.set_text_content(Some(&text));
    }

    fn draw(&self, now_ms: f64, chosen: usize) {
        let context = &self.canvas;
        let (width, height) = (f64::from(CANVAS_WIDTH), f64::from(CANVAS_HEIGHT));
        context.set_fill_style_str(INK);
        context.fill_rect(0.0, 0.0, width, height);
        context.set_font("600 18px sans-serif");
        // The meters: short-term (dim), momentary (bright) and the held peak (tick).
        let (left, right, row) = (96.0, width - 8.0, 24.0);
        let place = |level: f64| {
            left + (right - left) * ((level - METER_FLOOR_DB) / -METER_FLOOR_DB).clamp(0.0, 1.0)
        };
        for (index, strip) in self.strips.iter().enumerate() {
            let top = 4.0 + index as f64 * row;
            context.set_fill_style_str(if index == chosen { BRASS_HI } else { LABEL });
            let name = strip.bus.map_or("Master", Bus::label);
            let _ = context.fill_text(name, 6.0, top + 17.0);
            context.set_fill_style_str(RULE);
            context.fill_rect(left, top + 4.0, right - left, row - 8.0);
            if let Some(level) = strip.levels.short_term(now_ms) {
                context.set_fill_style_str("#c6a36b66");
                context.fill_rect(left, top + 4.0, place(level) - left, row - 8.0);
            }
            if let Some(level) = strip.levels.momentary(now_ms) {
                context.set_fill_style_str(BRASS);
                context.fill_rect(left, top + 9.0, place(level) - left, row - 18.0);
            }
            if let Some(level) = strip.levels.peak_db() {
                context.set_fill_style_str(if level > -1.0 { HOT } else { BRASS_HI });
                context.fill_rect(place(level) - 1.5, top + 2.0, 3.0, row - 4.0);
            }
        }
        context.set_fill_style_str(RULE);
        for level in [-48.0, -36.0, -24.0, -12.0] {
            context.fill_rect(place(level), 4.0, 1.0, row * self.strips.len() as f64);
        }
        // The chosen source's waveform.
        let (wave_top, wave_height) = (160.0, 90.0);
        let middle = wave_top + wave_height / 2.0;
        context.set_fill_style_str(RULE);
        context.fill_rect(0.0, middle, width, 1.0);
        context.set_stroke_style_str(BRASS_HI);
        context.set_line_width(2.0);
        context.begin_path();
        let step = width / self.samples.len() as f64;
        for (index, sample) in self.samples.iter().enumerate() {
            let y = middle - f64::from(sample.clamp(-1.0, 1.0)) * wave_height / 2.0;
            if index == 0 {
                context.move_to(0.0, y);
            } else {
                context.line_to(index as f64 * step, y);
            }
        }
        context.stroke();
        // The spectrum: the master's (cool) under the chosen source's (brass).
        let (spectrum_top, spectrum_height) = (262.0, height - 266.0);
        let bin_hz = self.sample_rate / WINDOW as f32;
        for (bins, colour) in [(&self.master_spectrum, COOL), (&self.spectrum, BRASS)] {
            context.set_stroke_style_str(colour);
            context.begin_path();
            let mut started = false;
            for (index, level) in bins.iter().enumerate().skip(1) {
                let hertz = index as f32 * bin_hz;
                if !(SPECTRUM_LOW_HZ..=SPECTRUM_HIGH_HZ).contains(&hertz) {
                    continue;
                }
                let across =
                    (hertz / SPECTRUM_LOW_HZ).ln() / (SPECTRUM_HIGH_HZ / SPECTRUM_LOW_HZ).ln();
                let up = ((level - SPECTRUM_FLOOR_DB) / (SPECTRUM_TOP_DB - SPECTRUM_FLOOR_DB))
                    .clamp(0.0, 1.0);
                let (x, y) = (
                    f64::from(across) * width,
                    spectrum_top + spectrum_height * f64::from(1.0 - up),
                );
                if started {
                    context.line_to(x, y);
                } else {
                    context.move_to(x, y);
                    started = true;
                }
            }
            context.stroke();
        }
        context.set_fill_style_str(LABEL);
        for (hertz, label) in [(100.0_f32, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
            let across = (hertz / SPECTRUM_LOW_HZ).ln() / (SPECTRUM_HIGH_HZ / SPECTRUM_LOW_HZ).ln();
            let x = f64::from(across) * width;
            context.set_fill_style_str(RULE);
            context.fill_rect(x, spectrum_top, 1.0, spectrum_height);
            context.set_fill_style_str(LABEL);
            let _ = context.fill_text(label, x + 4.0, height - 6.0);
        }
    }
}

/// One strip's controls in `section`: name, fader, level, and (for a bus) mute and solo; and its
/// readout line.
fn strip(document: &Document, section: &Element, bus: Option<Bus>, level_db: f32) -> Option<Strip> {
    let row = element(document, "div", "mix-strip")?;
    let label = bus.map_or("Master", Bus::label);
    let name = element(document, "span", "mix-name")?;
    name.set_text_content(Some(label));
    row.append_child(&name).ok()?;
    let fader = input(document, "range")?;
    for (attribute, value) in [
        ("min", AudioMix::SILENT_DB),
        ("max", AudioMix::LOUDEST_DB),
        ("step", FADER_STEP_DB),
    ] {
        fader.set_attribute(attribute, &value.to_string()).ok()?;
    }
    fader.set_value_as_number(f64::from(level_db));
    fader
        .set_attribute("aria-label", &format!("{label} level in dB"))
        .ok()?;
    row.append_child(&fader).ok()?;
    let value = element(document, "span", "control-value")?;
    value.set_text_content(Some(&fader_text(level_db)));
    row.append_child(&value).ok()?;
    let (mute, solo) = match bus {
        Some(_) => (
            Some(switch(document, &row, "M", &format!("Mute {label}"))?),
            Some(switch(document, &row, "S", &format!("Solo {label}"))?),
        ),
        None => (None, None),
    };
    section.append_child(&row).ok()?;
    let readout = element(document, "div", "mix-readout")?;
    section.append_child(&readout).ok()?;
    Some(Strip {
        bus,
        fader,
        value,
        mute,
        solo,
        readout,
        levels: Levels::default(),
        shown_db: level_db,
    })
}

/// A mute or solo switch labelled `label` (read out as `name`) in `row`.
fn switch(
    document: &Document,
    row: &HtmlElement,
    label: &str,
    name: &str,
) -> Option<HtmlInputElement> {
    let holder = element(document, "label", "mix-switch")?;
    let checkbox = input(document, "checkbox")?;
    checkbox.set_attribute("aria-label", name).ok()?;
    holder.append_child(&checkbox).ok()?;
    holder
        .append_child(&document.create_text_node(label))
        .ok()?;
    row.append_child(&holder).ok()?;
    Some(checkbox)
}

fn input(document: &Document, kind: &str) -> Option<HtmlInputElement> {
    let input: HtmlInputElement = document.create_element("input").ok()?.dyn_into().ok()?;
    input.set_type(kind);
    Some(input)
}

fn fader_text(level_db: f32) -> String {
    if level_db <= AudioMix::SILENT_DB {
        "off".to_owned()
    } else {
        format!("{level_db:+.1}")
    }
}

fn reading(level: Option<f64>) -> String {
    level.map_or_else(|| "—".to_owned(), |level| format!("{level:.1}"))
}

fn gap_text(gap: Option<f64>) -> String {
    gap.map_or_else(|| "—".to_owned(), |gap| format!("{gap:.1} dB"))
}
