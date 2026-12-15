//! The performance panel (F shows or hides it; its heading opens it, with the presented rate on
//! the heading while it is closed): the frame-rate lock (a control, and keys 1, 3 and 0),
//! the presented frames per second, the present-to-present interval (this frame's, a smoothed
//! average and the worst of the last second), the missed deadlines of the last second, the paced
//! skips, the CPU time to encode and submit a frame, its GPU time where the browser offers
//! timestamp queries, and a line graph of the last five seconds of present intervals with the
//! lock's interval as the reference (a flat line is even pacing). Intervals are gaps between the
//! animation-frame timestamps of presented frames. While modelled figures are drawn, the same
//! numbers go to the effect log every `PERF_LOG_MS` (`perf:frame` entries, so the host's log has
//! the frame time with the models on).
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    CanvasRenderingContext2d, Document, HtmlCanvasElement, HtmlElement, HtmlOptionElement,
    HtmlSelectElement,
};

use countersplat_render::gpu_timing::{GpuFrameTimer, GpuTiming};

use crate::hud::{element, text_child};
use crate::pacing::{Due, FrameLock};
use crate::wire::{VfxLogEntry, VfxPhase};

/// How often the frame's numbers go to the effect log while models are drawn, in milliseconds.
const PERF_LOG_MS: f64 = 5000.0;
/// The effect log recipe of the frame's numbers.
const PERF_RECIPE: &str = "perf:frame";

/// How much history the graph shows, in milliseconds.
const HISTORY_MS: f64 = 5000.0;
/// The window the rate, the worst interval and the missed deadlines are taken over, in ms.
const RECENT_MS: f64 = 1000.0;
/// The weight of the newest interval in the smoothed average.
const SMOOTHING: f64 = 0.1;
/// The reference interval when unlocked: a 60 Hz frame.
const UNLOCKED_REFERENCE_MS: f64 = 1000.0 / 60.0;
/// The graph's top is twice the reference interval or the worst interval shown, at most this.
const GRAPH_CEILING_MS: f64 = 150.0;
/// The graph's size in CSS pixels.
const GRAPH_CSS: (f64, f64) = (260.0, 72.0);
/// The house palette's good, warning and danger colours (`--ui-hp-high`, `--ui-warn`,
/// `--ui-danger` in `static/battle-theme.css`), the brass reference line and the ink ground.
const GOOD_COLOUR: &str = "#6cdb88";
const FAIR_COLOUR: &str = "#f8d74c";
const POOR_COLOUR: &str = "#f05a5c";
const REFERENCE_COLOUR: &str = "rgba(198, 163, 107, 0.6)";
const GRAPH_BACKGROUND: &str = "rgba(9, 19, 29, 0.7)";
/// How often a GPU timing is captured, in milliseconds.
const GPU_SAMPLE_MS: f64 = 250.0;
/// An interval counts as on time up to this much past the reference, in milliseconds.
const ON_TIME_TOLERANCE_MS: f64 = 2.0;

/// One presented frame.
#[derive(Clone, Copy)]
struct Presented {
    at_ms: f64,
    /// Milliseconds since the previous presented frame.
    interval_ms: f64,
    missed: bool,
}

/// The recent presented frames.
#[derive(Default)]
struct Presents {
    frames: VecDeque<Presented>,
    previous_ms: Option<f64>,
    smoothed_ms: Option<f64>,
}

impl Presents {
    fn record(&mut self, now_ms: f64, due: Due) {
        if let Some(previous) = self.previous_ms.replace(now_ms) {
            let interval_ms = (now_ms - previous).max(0.0);
            self.frames.push_back(Presented {
                at_ms: now_ms,
                interval_ms,
                missed: due.missed,
            });
            self.smoothed_ms = Some(match self.smoothed_ms {
                Some(smoothed) => smoothed + (interval_ms - smoothed) * SMOOTHING,
                None => interval_ms,
            });
        }
        while self
            .frames
            .front()
            .is_some_and(|frame| now_ms - frame.at_ms > HISTORY_MS)
        {
            self.frames.pop_front();
        }
    }

    /// The presented rate over `window_ms`: its frames over the time their intervals
    /// span, so a steady 30 fps reads 30 whichever frames the window's edge cuts.
    fn window_rate(&self, now_ms: f64, window_ms: f64) -> f64 {
        let (count, span_ms) = self
            .in_window(now_ms, window_ms)
            .fold((0.0, 0.0), |(count, span), frame| {
                (count + 1.0, span + frame.interval_ms)
            });
        if span_ms > 0.0 {
            count * 1000.0 / span_ms
        } else {
            0.0
        }
    }

    fn rate(&self, now_ms: f64) -> f64 {
        self.window_rate(now_ms, RECENT_MS)
    }

    fn in_window(&self, now_ms: f64, window_ms: f64) -> impl Iterator<Item = &Presented> {
        self.frames
            .iter()
            .filter(move |frame| now_ms - frame.at_ms < window_ms)
    }

    fn recent(&self, now_ms: f64) -> impl Iterator<Item = &Presented> {
        self.in_window(now_ms, RECENT_MS)
    }
}

/// The colour of an interval against the reference: on time, up to twice it, or slower.
fn band_colour(interval_ms: f64, reference_ms: f64) -> &'static str {
    if interval_ms <= reference_ms + ON_TIME_TOLERANCE_MS {
        GOOD_COLOUR
    } else if interval_ms <= reference_ms * 2.0 + ON_TIME_TOLERANCE_MS {
        FAIR_COLOUR
    } else {
        POOR_COLOUR
    }
}

/// GPU time of one presented frame every `GPU_SAMPLE_MS`, through the vendored one-shot timer.
struct GpuClock {
    timer: Option<GpuFrameTimer>,
    started_ms: f64,
    latest_ms: Option<f64>,
    /// The latest timing's named parts (splats, figures, motion blur, marks, post), in
    /// milliseconds.
    latest_spans: Vec<(&'static str, f64)>,
}

/// The panel on the page and what it shows.
pub struct PerfPanel {
    panel: HtmlElement,
    /// The presented rate on the panel's heading.
    heading_rate: HtmlElement,
    rate: HtmlElement,
    timing: HtmlElement,
    /// The GPU time and its parts, on their own line so the panel stays narrow.
    gpu_timing: HtmlElement,
    lock_picker: HtmlSelectElement,
    context: CanvasRenderingContext2d,
    presents: Presents,
    gpu: Option<GpuClock>,
    /// A lock picked in the control and not yet applied.
    picked: Rc<Cell<Option<FrameLock>>>,
    shown: bool,
    /// When the frame's numbers last went to the effect log.
    logged_ms: f64,
    /// The control's change listener, kept for as long as the control is on the page.
    _picker_listener: Closure<dyn FnMut()>,
}

impl PerfPanel {
    /// Adds the panel to the page with `lock` picked; `gpu_timing` when the device has timestamp
    /// queries.
    pub fn new(document: &Document, lock: FrameLock, gpu_timing: bool) -> Option<Self> {
        let panel = element(document, "details", "perf bt-panel")?;
        let heading = element(document, "summary", "perf-heading")?;
        text_child(document, &heading, "span", "perf-name", "Performance")?;
        let heading_rate = text_child(document, &heading, "span", "perf-rate", "")?;
        panel.append_child(&heading).ok()?;
        let body = element(document, "div", "perf-body")?;
        let rate = element(document, "div", "perf-line")?;
        let timing = element(document, "div", "perf-line")?;
        let gpu_line = element(document, "div", "perf-line")?;
        let lock_picker: HtmlSelectElement = element(document, "select", "bt-select perf-lock")?
            .dyn_into()
            .ok()?;
        lock_picker.set_title("Frame-rate lock (Alt+1, Alt+3, Alt+0)");
        for choice in FrameLock::ALL {
            let option: HtmlOptionElement =
                document.create_element("option").ok()?.dyn_into().ok()?;
            option.set_value(choice.key());
            option.set_text(choice.label());
            lock_picker.append_child(&option).ok()?;
        }
        lock_picker.set_value(lock.key());
        let picked = Rc::new(Cell::new(None));
        let (chosen, sink) = (lock_picker.clone(), Rc::clone(&picked));
        let listener = Closure::<dyn FnMut()>::new(move || {
            sink.set(FrameLock::from_key(&chosen.value()));
        });
        lock_picker
            .add_event_listener_with_callback("change", listener.as_ref().unchecked_ref())
            .ok()?;
        let canvas: HtmlCanvasElement = document.create_element("canvas").ok()?.dyn_into().ok()?;
        let ratio = web_sys::window()?.device_pixel_ratio();
        canvas.set_width((GRAPH_CSS.0 * ratio).round() as u32);
        canvas.set_height((GRAPH_CSS.1 * ratio).round() as u32);
        let style = canvas.style();
        style
            .set_property("width", &format!("{}px", GRAPH_CSS.0))
            .ok()?;
        style
            .set_property("height", &format!("{}px", GRAPH_CSS.1))
            .ok()?;
        let context: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
        context.scale(ratio, ratio).ok()?;
        body.append_child(&lock_picker).ok()?;
        for part in [&rate, &timing, &gpu_line] {
            body.append_child(part).ok()?;
        }
        body.append_child(&canvas).ok()?;
        panel.append_child(&body).ok()?;
        document.body()?.append_child(&panel).ok()?;
        Some(Self {
            panel,
            heading_rate,
            rate,
            timing,
            gpu_timing: gpu_line,
            lock_picker,
            context,
            presents: Presents::default(),
            gpu: gpu_timing.then_some(GpuClock {
                timer: None,
                started_ms: f64::NEG_INFINITY,
                latest_ms: None,
                latest_spans: Vec::new(),
            }),
            picked,
            shown: true,
            logged_ms: f64::NEG_INFINITY,
            _picker_listener: listener,
        })
    }

    /// Shows or hides the panel.
    pub fn toggle(&mut self) {
        self.shown = !self.shown;
        // A refused style change leaves the panel as it was.
        let _ = self
            .panel
            .style()
            .set_property("display", if self.shown { "block" } else { "none" });
    }

    /// The lock picked in the control since the last call, if any.
    pub fn take_picked(&self) -> Option<FrameLock> {
        self.picked.take()
    }

    /// Shows `lock` in the control (after a key changed it).
    pub fn show_lock(&self, lock: FrameLock) {
        self.lock_picker.set_value(lock.key());
    }

    /// Starts a GPU timing in `encoder` when one is due (before the frame's work is encoded).
    pub fn begin_gpu(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        now_ms: f64,
    ) {
        let Some(clock) = self.gpu.as_mut().filter(|clock| clock.timer.is_none()) else {
            return;
        };
        if now_ms - clock.started_ms < GPU_SAMPLE_MS {
            return;
        }
        if let Some(timer) = GpuFrameTimer::new(device)
            && timer.begin(encoder, now_ms.to_bits())
        {
            clock.timer = Some(timer);
            clock.started_ms = now_ms;
        }
    }

    /// Ends the part of the frame's GPU work named `label` and starts the next part.
    pub fn mark_gpu(&self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some(timer) = self.gpu.as_ref().and_then(|clock| clock.timer.as_ref()) {
            timer.mark(encoder, label);
        }
    }

    /// Ends the GPU timing begun this frame with its last part, `label` (after the frame's work
    /// is encoded).
    pub fn end_gpu(&self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some(timer) = self.gpu.as_ref().and_then(|clock| clock.timer.as_ref()) {
            timer.end(encoder, label);
        }
    }

    /// Starts reading the GPU timing back once the frame's encoder is submitted.
    pub fn gpu_submitted(&self, queue: &wgpu::Queue) {
        if let Some(timer) = self.gpu.as_ref().and_then(|clock| clock.timer.as_ref()) {
            timer.submitted(queue);
        }
    }

    /// Records the frame presented at `now_ms` (which met its deadline as `due`, under `lock`,
    /// after `skips` paced skips) that took `cpu_ms` to encode and submit, and redraws the panel
    /// when it is shown.
    pub fn presented(&mut self, now_ms: f64, due: Due, cpu_ms: f64, lock: FrameLock, skips: u32) {
        self.presents.record(now_ms, due);
        if let Some(clock) = self.gpu.as_mut() {
            match clock.timer.as_ref().map(GpuFrameTimer::timing) {
                Some(GpuTiming::Complete {
                    milliseconds,
                    spans,
                    ..
                }) => {
                    clock.latest_ms = Some(milliseconds);
                    clock.latest_spans = spans;
                    clock.timer = None;
                }
                Some(GpuTiming::Failed { .. }) => clock.timer = None,
                _ => {}
            }
        }
        if !self.shown {
            return;
        }
        let Some(latest) = self.presents.frames.back().map(|frame| frame.interval_ms) else {
            return;
        };
        let smoothed = self.presents.smoothed_ms.unwrap_or(latest);
        let presented = self.presents.rate(now_ms).round();
        let worst = self
            .presents
            .recent(now_ms)
            .map(|frame| frame.interval_ms)
            .fold(0.0, f64::max);
        let missed = self
            .presents
            .recent(now_ms)
            .filter(|frame| frame.missed)
            .count();
        let target = match lock.interval_ms() {
            Some(interval) => format!("Target {:.0} fps", 1000.0 / interval),
            None => "Unlocked".to_owned(),
        };
        self.heading_rate
            .set_text_content(Some(&match lock.interval_ms() {
                Some(interval) => format!("{presented} of {:.0} fps", 1000.0 / interval),
                None => format!("{presented} fps"),
            }));
        if !self.panel.has_attribute("open") {
            return;
        }
        self.rate.set_text_content(Some(&format!(
            "{target}, presented {presented} fps, missed {missed}/s, skips {skips}"
        )));
        let gpu = self.gpu.as_ref().map_or(String::new(), |clock| {
            let parts: Vec<String> = clock
                .latest_spans
                .iter()
                .map(|(label, span_ms)| format!("{label} {span_ms:.2}"))
                .collect();
            clock.latest_ms.map_or(String::new(), |gpu_ms| {
                format!("GPU {gpu_ms:.2} ms: {}", parts.join(", "))
            })
        });
        self.timing.set_text_content(Some(&format!(
            "Interval {latest:.1} ms (average {smoothed:.1}, worst {worst:.1}), CPU {cpu_ms:.1} ms"
        )));
        self.gpu_timing.set_text_content(Some(&gpu));
        self.draw_graph(now_ms, lock.interval_ms().unwrap_or(UNLOCKED_REFERENCE_MS));
    }

    /// Every `PERF_LOG_MS` while `models` modelled figures are drawn, the frame's numbers at
    /// `now_ms` (`cpu_ms` this frame's encode time) as `perf:frame` effect log entries, `seq` the
    /// model count, each part (`presented-fps`, `interval-us`, `worst-us`, `cpu-us`, `gpu-us`,
    /// `gpu-<span>-us`) its value in `duration_ms`: frames, or microseconds.
    pub fn log_entries(&mut self, now_ms: f64, cpu_ms: f64, models: usize) -> Vec<VfxLogEntry> {
        if models == 0 || now_ms - self.logged_ms < PERF_LOG_MS {
            return Vec::new();
        }
        self.logged_ms = now_ms;
        let window: Vec<f64> = self
            .presents
            .in_window(now_ms, PERF_LOG_MS)
            .map(|frame| frame.interval_ms)
            .collect();
        let mut parts = vec![
            (
                "presented-fps".to_owned(),
                self.presents.window_rate(now_ms, PERF_LOG_MS),
            ),
            (
                "interval-us".to_owned(),
                self.presents.smoothed_ms.unwrap_or(0.0) * 1000.0,
            ),
            (
                "worst-us".to_owned(),
                window.iter().copied().fold(0.0, f64::max) * 1000.0,
            ),
            ("cpu-us".to_owned(), cpu_ms * 1000.0),
        ];
        if let Some(clock) = &self.gpu
            && let Some(gpu_ms) = clock.latest_ms
        {
            parts.push(("gpu-us".to_owned(), gpu_ms * 1000.0));
            parts.extend(
                clock
                    .latest_spans
                    .iter()
                    .map(|(label, span_ms)| (format!("gpu-{label}-us"), span_ms * 1000.0)),
            );
        }
        parts
            .into_iter()
            .map(|(part, value)| VfxLogEntry {
                seq: models as u64,
                recipe: PERF_RECIPE.to_owned(),
                part,
                phase: VfxPhase::Start,
                at_ms: now_ms,
                duration_ms: value,
                hit: None,
                play_ms: None,
            })
            .collect()
    }

    fn draw_graph(&self, now_ms: f64, reference_ms: f64) {
        let (width, height) = GRAPH_CSS;
        let context = &self.context;
        context.clear_rect(0.0, 0.0, width, height);
        context.set_fill_style_str(GRAPH_BACKGROUND);
        context.fill_rect(0.0, 0.0, width, height);
        let frames = &self.presents.frames;
        let top_ms = frames
            .iter()
            .map(|frame| frame.interval_ms)
            .fold(reference_ms * 2.0, f64::max)
            .min(GRAPH_CEILING_MS);
        let y = |interval_ms: f64| height - interval_ms.min(top_ms) / top_ms * height;
        let x = |at_ms: f64| (at_ms - (now_ms - HISTORY_MS)) / HISTORY_MS * width;
        context.set_line_width(1.0);
        context.set_stroke_style_str(REFERENCE_COLOUR);
        context.begin_path();
        context.move_to(0.0, y(reference_ms));
        context.line_to(width, y(reference_ms));
        context.stroke();
        context.set_line_width(1.5);
        for (from, to) in frames.iter().zip(frames.iter().skip(1)) {
            context.set_stroke_style_str(band_colour(to.interval_ms, reference_ms));
            context.begin_path();
            context.move_to(x(from.at_ms), y(from.interval_ms));
            context.line_to(x(to.at_ms), y(to.interval_ms));
            context.stroke();
        }
    }
}
