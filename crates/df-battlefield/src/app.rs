//! The page: it checks for WebGPU, reads the level list and the fight the host holds on the chosen
//! level (`?level=<id>`, else the first), draws them every animation frame and turns pointer input
//! into camera moves. Keys: C toggles the roof cutaway over the battle area, F the performance
//! panel, and 1, 3 and 0 lock the frame rate at 24 or 30 frames a second or unlock it (also
//! `?fps=24|30|0`, kept in the address). It never decides anything about the fight.
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{
    AddEventListenerOptions, Document, EventTarget, HtmlCanvasElement, KeyboardEvent, PointerEvent,
    UrlSearchParams, WheelEvent, Window,
};

use crate::camera::OrbitCamera;
use crate::fetch;
use crate::hud::{Hud, show_message};
use crate::overlay::Overlay;
use crate::pacing::{Due, FrameLock, Pacer};
use crate::perf::PerfPanel;
use crate::splat::{Cutaway, SplatLevel, depth_target};
use crate::wire::{BattleView, LevelEntry, LevelList, path, state_address};

/// The canvas's element id in `index.html`.
const CANVAS_ID: &str = "battlefield";
const NO_WEBGPU: &str = "This battlefield needs WebGPU. Open it in a recent Chrome or Edge on a \
desktop computer, with hardware acceleration on.";
/// Pixels of drag before a press counts as a drag, so a click does not nudge the camera.
const DRAG_START_PX: f32 = 2.0;
/// The roof cutaway's defaults until the scene manifest sets them: splats higher than this above
/// the grid's floor are cut over the grid and this margin round it, in metres. The Barn's side bays
/// have ceilings 2.1 to 2.3 m above its floor (measured from its voxels), so the cut is below them.
const CUTAWAY_HEIGHT_M: f32 = 2.0;
const CUTAWAY_MARGIN_M: f32 = 1.5;
/// The page address's frame-rate lock parameter.
const LOCK_PARAMETER: &str = "fps";

/// Starts the page once the module is loaded.
#[wasm_bindgen(start)]
pub fn start() {
    spawn_local(async {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        if let Err(problem) = run(&document).await {
            show_message(&document, &problem);
        }
    });
}

/// What a press is doing to the camera.
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Orbit,
    Pan,
}

struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    depth: wgpu::TextureView,
    /// Whether the device has timestamp queries (GPU timing).
    timestamps: bool,
}

struct App {
    window: Window,
    canvas: HtmlCanvasElement,
    gpu: Gpu,
    level: LevelEntry,
    splats: SplatLevel,
    overlay: Overlay,
    hud: Hud,
    perf: PerfPanel,
    pacer: Pacer,
    /// The roof cutaway over the battle area (none without a fight), and whether it is on.
    cutaway: Option<Cutaway>,
    cutaway_on: bool,
    camera: OrbitCamera,
    drag: Option<(Drag, f32, f32, bool)>,
    frames: u32,
    frames_since_ms: f64,
    frames_per_second: f32,
    /// Pointer and wheel listeners, kept for the page's life.
    listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
}

async fn run(document: &Document) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let gpu_present = js_sys::Reflect::get(&window.navigator(), &JsValue::from_str("gpu"))
        .map(|gpu| !gpu.is_undefined() && !gpu.is_null())
        .unwrap_or(false);
    if !gpu_present {
        return Err(NO_WEBGPU.to_owned());
    }
    let list: LevelList = fetch::json(path::LEVELS)
        .await
        .map_err(|error| error.to_string())?;
    let query = window
        .location()
        .search()
        .ok()
        .and_then(|search| UrlSearchParams::new_with_str(&search).ok());
    let wanted = query.as_ref().and_then(|query| query.get("level"));
    let lock = query
        .as_ref()
        .and_then(|query| query.get(LOCK_PARAMETER))
        .and_then(|key| FrameLock::from_key(&key))
        .unwrap_or_default();
    let level = list
        .levels
        .iter()
        .find(|level| Some(&level.id) == wanted.as_ref())
        .or_else(|| list.levels.first())
        .cloned()
        .ok_or("The battle host serves no levels: check its levels directory.")?;
    let battle: Result<BattleView, _> = fetch::json(&state_address(&level.id)).await;
    let canvas: HtmlCanvasElement = document
        .get_element_by_id(CANVAS_ID)
        .and_then(|element| element.dyn_into().ok())
        .ok_or("the page has no battlefield canvas")?;
    let (width, height) = canvas_size(&window, &canvas);
    canvas.set_width(width);
    canvas.set_height(height);
    let gpu = Gpu::new(&canvas, width, height)
        .await
        .map_err(|problem| format!("{NO_WEBGPU} ({problem})"))?;
    let splats = SplatLevel::load(&gpu.device, &gpu.queue, gpu.view_format, &level)
        .await
        .map_err(|error| format!("{}: {error}", level.name))?;
    let mut overlay = Overlay::new(&gpu.device, gpu.view_format);
    let mut hud = Hud::new(document, &list.levels, &level).ok_or("the page refused the panel")?;
    let perf =
        PerfPanel::new(document, lock, gpu.timestamps).ok_or("the page refused the panel")?;
    let cutaway = battle
        .as_ref()
        .ok()
        .map(|battle| Cutaway::over_grid(&battle.grid, CUTAWAY_HEIGHT_M, CUTAWAY_MARGIN_M));
    hud.set_cutaway(cutaway.is_some());
    let camera = match &battle {
        Ok(battle) => {
            overlay.set_battle(&gpu.device, battle);
            hud.set_battle(battle);
            let grid = &battle.grid;
            let span_m = f32::from(grid.cols.max(grid.rows)) * grid.square_m;
            let centre = [
                grid.origin_m[0] + f32::from(grid.cols) * grid.square_m * 0.5,
                grid.origin_m[1],
                grid.origin_m[2] + f32::from(grid.rows) * grid.square_m * 0.5,
            ];
            OrbitCamera::new(centre, span_m * 1.1 + 4.0, span_m * 20.0 + 300.0)
        }
        Err(error) => {
            hud.set_problem(&format!("{}: no fight ({error})", level.name));
            OrbitCamera::new([0.0, 0.0, 0.0], 20.0, 1000.0)
        }
    };
    let app = Rc::new(RefCell::new(App {
        window: window.clone(),
        canvas: canvas.clone(),
        gpu,
        level,
        splats,
        overlay,
        hud,
        perf,
        pacer: Pacer::new(lock),
        cutaway,
        cutaway_on: true,
        camera,
        drag: None,
        frames: 0,
        frames_since_ms: 0.0,
        frames_per_second: 0.0,
        listeners: Vec::new(),
    }));
    listen(&app, &canvas, &window)?;
    start_frames(app, &window)
}

/// The canvas's size in device pixels.
fn canvas_size(window: &Window, canvas: &HtmlCanvasElement) -> (u32, u32) {
    let ratio = window.device_pixel_ratio();
    // Client sizes are small non-negative CSS pixel counts.
    let size = |css: i32| ((f64::from(css.max(1)) * ratio).round() as u32).max(1);
    (size(canvas.client_width()), size(canvas.client_height()))
}

impl Gpu {
    async fn new(canvas: &HtmlCanvasElement, width: u32, height: u32) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|error| error.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(|error| error.to_string())?;
        // The splat pool needs large storage buffers; ask for what CounterSplat's host asks for.
        let limits = adapter.limits();
        let required_limits = wgpu::Limits {
            max_texture_dimension_2d: limits.max_texture_dimension_2d.clamp(8192, 16384),
            max_storage_buffer_binding_size: limits
                .max_storage_buffer_binding_size
                .clamp(128 << 20, 1 << 30),
            max_buffer_size: limits.max_buffer_size.clamp(256 << 20, 1 << 30),
            ..wgpu::Limits::default()
        };
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if timestamps {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features,
                required_limits,
                ..Default::default()
            })
            .await
            .map_err(|error| error.to_string())?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| format.is_srgb())
            .or_else(|| capabilities.formats.first().copied())
            .ok_or("the canvas has no format")?;
        let view_format = format.add_srgb_suffix();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: *capabilities
                .alpha_modes
                .first()
                .ok_or("the canvas has no alpha mode")?,
            view_formats: if view_format == format {
                vec![]
            } else {
                vec![view_format]
            },
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let depth = depth_target(&device, width, height);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            view_format,
            depth,
            timestamps,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        let limit = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, limit), height.clamp(1, limit));
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth = depth_target(&self.device, width, height);
    }
}

impl App {
    /// An animation-frame tick: renders when the frame-rate lock's deadline is reached, and
    /// does no GPU work otherwise.
    fn tick(&mut self, now_ms: f64) -> Result<(), String> {
        if let Some(lock) = self.perf.take_picked() {
            self.set_lock(lock);
        }
        let Some(due) = self.pacer.due(now_ms) else {
            return Ok(());
        };
        if due.resynced {
            web_sys::console::info_1(&JsValue::from_str(&format!(
                "BATTLE paced skip count={} late_ms={:.1}",
                self.pacer.skips(),
                due.late_ms
            )));
        }
        self.frame(now_ms, due)
    }

    fn set_lock(&mut self, lock: FrameLock) {
        self.pacer.set_lock(lock);
        self.perf.show_lock(lock);
        remember_lock(&self.window, lock);
    }

    fn frame(&mut self, now_ms: f64, due: Due) -> Result<(), String> {
        let started_ms = self.window.performance().map(|clock| clock.now());
        let (width, height) = canvas_size(&self.window, &self.canvas);
        if (self.canvas.width(), self.canvas.height()) != (width, height) {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);
        let (width, height) = (self.gpu.config.width, self.gpu.config.height);
        let camera = self.camera.frame(width, height);
        self.splats.update(&camera, (now_ms / 1000.0) as f32);
        let texture = match self.gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.gpu
                    .surface
                    .configure(&self.gpu.device, &self.gpu.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err("The WebGPU canvas was lost; reload the page.".to_owned());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("The WebGPU canvas failed validation; reload the page.".to_owned());
            }
        };
        let color = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gpu.view_format),
            ..Default::default()
        });
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.perf.begin_gpu(&self.gpu.device, &mut encoder, now_ms);
        let cutaway = self.cutaway.as_ref().filter(|_| self.cutaway_on);
        self.splats.draw(
            &self.gpu.queue,
            &mut encoder,
            &color,
            &self.gpu.depth,
            &camera,
            cutaway,
        );
        self.overlay.draw(
            &self.gpu.queue,
            &mut encoder,
            &color,
            &self.gpu.depth,
            &camera,
        );
        self.perf.end_gpu(&mut encoder);
        self.gpu.queue.submit(Some(encoder.finish()));
        self.perf.gpu_submitted(&self.gpu.queue);
        self.gpu.queue.present(texture);
        let cpu_ms = match (started_ms, self.window.performance()) {
            (Some(started), Some(clock)) => clock.now() - started,
            _ => 0.0,
        };
        self.perf
            .presented(now_ms, due, cpu_ms, self.pacer.lock(), self.pacer.skips());
        let css = (
            self.canvas.client_width() as f32,
            self.canvas.client_height() as f32,
        );
        self.hud.place_labels(&camera, css.0, css.1);
        self.count_frame(now_ms);
        Ok(())
    }

    fn count_frame(&mut self, now_ms: f64) {
        self.frames += 1;
        let elapsed_ms = now_ms - self.frames_since_ms;
        if elapsed_ms >= 500.0 {
            self.frames_per_second = (f64::from(self.frames) * 1000.0 / elapsed_ms) as f32;
            self.frames = 0;
            self.frames_since_ms = now_ms;
            self.hud.set_stats(
                self.splats.resident_splats(),
                self.level.splats,
                self.frames_per_second,
            );
        }
    }

    fn key(&mut self, event: &KeyboardEvent) {
        if event.ctrl_key() || event.meta_key() || event.alt_key() || event.repeat() {
            return;
        }
        match event.code().as_str() {
            "KeyC" if self.cutaway.is_some() => {
                self.cutaway_on = !self.cutaway_on;
                self.hud.set_cutaway(self.cutaway_on);
            }
            "KeyF" => self.perf.toggle(),
            "Digit1" | "Numpad1" => self.set_lock(FrameLock::Fps24),
            "Digit3" | "Numpad3" => self.set_lock(FrameLock::Fps30),
            "Digit0" | "Numpad0" => self.set_lock(FrameLock::Unlocked),
            _ => {}
        }
    }

    fn press(&mut self, event: &PointerEvent) {
        let drag = match event.button() {
            0 if !event.shift_key() => Drag::Orbit,
            0..=2 => Drag::Pan,
            _ => return,
        };
        // Capture keeps the drag when the pointer leaves the canvas; without it the drag still works.
        let _ = self.canvas.set_pointer_capture(event.pointer_id());
        self.drag = Some((
            drag,
            event.client_x() as f32,
            event.client_y() as f32,
            false,
        ));
    }

    fn pointer_moved(&mut self, event: &PointerEvent) {
        let Some((drag, x, y, moving)) = self.drag else {
            return;
        };
        let (to_x, to_y) = (event.client_x() as f32, event.client_y() as f32);
        let (dx, dy) = (to_x - x, to_y - y);
        if !moving && dx.abs().max(dy.abs()) < DRAG_START_PX {
            return;
        }
        match drag {
            Drag::Orbit => self.camera.orbit(dx, dy),
            Drag::Pan => self.camera.pan(dx, dy, self.canvas.client_height() as f32),
        }
        self.drag = Some((drag, to_x, to_y, true));
    }
}

/// Registers `handler` for `kind` on `target`, with the app reached weakly so the listeners do not
/// keep it alive on their own.
fn on(
    app: &Rc<RefCell<App>>,
    target: &EventTarget,
    kind: &str,
    passive: bool,
    handler: fn(&mut App, &web_sys::Event),
) -> Result<(), String> {
    let weak: Weak<RefCell<App>> = Rc::downgrade(app);
    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        if let Some(app) = weak.upgrade() {
            handler(&mut app.borrow_mut(), &event);
        }
    });
    let options = AddEventListenerOptions::new();
    options.set_passive(passive);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            listener.as_ref().unchecked_ref(),
            &options,
        )
        .map_err(|_| format!("the page refused the {kind} listener"))?;
    app.borrow_mut().listeners.push(listener);
    Ok(())
}

fn listen(
    app: &Rc<RefCell<App>>,
    canvas: &HtmlCanvasElement,
    window: &Window,
) -> Result<(), String> {
    on(app, window, "keydown", true, |app, event| {
        if let Some(event) = event.dyn_ref::<KeyboardEvent>() {
            app.key(event);
        }
    })?;
    on(app, canvas, "pointerdown", true, |app, event| {
        if let Some(event) = event.dyn_ref::<PointerEvent>() {
            app.press(event);
        }
    })?;
    on(app, canvas, "pointermove", true, |app, event| {
        if let Some(event) = event.dyn_ref::<PointerEvent>() {
            app.pointer_moved(event);
        }
    })?;
    for kind in ["pointerup", "pointercancel"] {
        on(app, canvas, kind, true, |app, _| app.drag = None)?;
    }
    on(app, canvas, "wheel", false, |app, event| {
        if let Some(event) = event.dyn_ref::<WheelEvent>() {
            event.prevent_default();
            app.camera.zoom(event.delta_y() as f32);
        }
    })?;
    on(app, canvas, "contextmenu", false, |_, event| {
        event.prevent_default()
    })
}

/// Keeps `lock` in the page address (`?fps=`), so a reload keeps it; the level stays as it is.
fn remember_lock(window: &Window, lock: FrameLock) {
    let location = window.location();
    let Some(query) = location
        .search()
        .ok()
        .and_then(|search| UrlSearchParams::new_with_str(&search).ok())
    else {
        return;
    };
    query.set(LOCK_PARAMETER, lock.key());
    let address = format!("?{}", String::from(query.to_string()));
    if let Ok(history) = window.history() {
        // A refused address change only means a reload forgets the lock.
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&address));
    }
}

/// Runs `App::tick` on every animation frame. The frame callback holds itself, so the loop lives
/// as long as the page; a frame error stops it and shows the error.
fn start_frames(app: Rc<RefCell<App>>, window: &Window) -> Result<(), String> {
    type FrameLoop = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;
    let next: FrameLoop = Rc::new(RefCell::new(None));
    let first = Rc::clone(&next);
    let frame_window = window.clone();
    *first.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let result = app.borrow_mut().tick(now_ms);
        if let Err(problem) = result {
            if let Some(document) = frame_window.document() {
                show_message(&document, &problem);
            }
            next.borrow_mut().take();
            return;
        }
        if let Some(callback) = next.borrow().as_ref() {
            // A refused request ends the loop; the last frame stays on screen.
            let _ = frame_window.request_animation_frame(callback.as_ref().unchecked_ref());
        }
    }));
    let callback = first.borrow();
    let callback = callback.as_ref().ok_or("the frame loop was not made")?;
    window
        .request_animation_frame(callback.as_ref().unchecked_ref())
        .map_err(|_| "the page refused animation frames".to_owned())?;
    Ok(())
}
