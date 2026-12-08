//! The page: it checks for WebGPU, reads the level list and the fight the host holds on the chosen
//! level (`?level=<id>`, else the first), draws them every animation frame and turns pointer input
//! into camera moves. Keys: C toggles the roof cutaway over the battle area, F the performance
//! panel, 1, 3 and 0 lock the frame rate at 24 or 30 frames a second or unlock it (also
//! `?fps=24|30|0`, kept in the address), and P, N and R pause the battle's paced ticks, play the
//! next turn and restart it (the host's dev actions). The page reads the battle again at the
//! host's tick pace and moves tokens smoothly to their new squares. It never decides anything
//! about the fight.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AddEventListenerOptions, Document, EventTarget, HtmlCanvasElement, KeyboardEvent, PointerEvent,
    UrlSearchParams, WheelEvent, Window,
};

use crate::camera::OrbitCamera;
use crate::fetch;
use crate::hud::{Hud, show_message};
use crate::overlay::{Overlay, Token};
use crate::pacing::{Due, FrameLock, Pacer};
use crate::perf::PerfPanel;
use crate::splat::{Cutaway, SplatLevel, depth_target};
use crate::wire::{BattleView, DevReply, LevelEntry, LevelList, dev_address, path, state_address};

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
/// How long a token takes to slide to its new square, in milliseconds.
const MOVE_MS: f64 = 400.0;
/// How often the battle is read when the host has not said its pace yet, in milliseconds.
const DEFAULT_POLL_MS: u32 = 1200;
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
    /// The newest battle read from the host.
    battle: Option<BattleView>,
    /// Each combatant's token slide, by id.
    motions: BTreeMap<String, Motion>,
    /// Whether the tokens must be built again on the next frame.
    tokens_stale: bool,
    /// The app itself, for the dev actions keys start.
    this: Weak<RefCell<App>>,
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
    let hud = Hud::new(document, &list.levels, &level).ok_or("the page refused the panel")?;
    let perf =
        PerfPanel::new(document, lock, gpu.timestamps).ok_or("the page refused the panel")?;
    let cutaway = battle
        .as_ref()
        .ok()
        .map(|battle| Cutaway::over_grid(&battle.grid, CUTAWAY_HEIGHT_M, CUTAWAY_MARGIN_M));
    hud.set_cutaway(cutaway.is_some());
    let camera = match &battle {
        Ok(battle) => {
            overlay.set_grid(&gpu.device, &battle.grid);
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
        battle: None,
        motions: BTreeMap::new(),
        tokens_stale: false,
        this: Weak::new(),
        drag: None,
        frames: 0,
        frames_since_ms: 0.0,
        frames_per_second: 0.0,
        listeners: Vec::new(),
    }));
    {
        let mut state = app.borrow_mut();
        state.this = Rc::downgrade(&app);
        if let Ok(battle) = battle {
            let now_ms = window.performance().map_or(0.0, |clock| clock.now());
            state.show_battle(battle, now_ms);
        }
    }
    listen(&app, &canvas, &window)?;
    spawn_local(poll_battle(Rc::downgrade(&app), window.clone()));
    start_frames(app, &window)
}

/// A token sliding from one point to another (metres), from `started_ms`.
#[derive(Clone, Copy, PartialEq)]
struct Motion {
    from: [f32; 3],
    to: [f32; 3],
    started_ms: f64,
}

impl Motion {
    fn at(&self, now_ms: f64) -> [f32; 3] {
        let t = ((now_ms - self.started_ms) / MOVE_MS).clamp(0.0, 1.0) as f32;
        let eased = t * t * (3.0 - 2.0 * t);
        [0, 1, 2].map(|axis| self.from[axis] + (self.to[axis] - self.from[axis]) * eased)
    }

    fn moving(&self, now_ms: f64) -> bool {
        now_ms - self.started_ms < MOVE_MS && self.from != self.to
    }
}

/// Reads the battle again at the host's tick pace for as long as the page lives.
async fn poll_battle(app: Weak<RefCell<App>>, window: Window) {
    loop {
        let Some(pace_ms) = app.upgrade().map(|app| {
            app.borrow()
                .battle
                .as_ref()
                .map_or(DEFAULT_POLL_MS, |battle| battle.tick_ms)
        }) else {
            return;
        };
        sleep_ms(&window, pace_ms).await;
        refresh_battle(&app, &window).await;
    }
}

/// Reads the battle now and shows it.
async fn refresh_battle(app: &Weak<RefCell<App>>, window: &Window) {
    let Some(level) = app.upgrade().map(|app| app.borrow().level.id.clone()) else {
        return;
    };
    let read: Result<BattleView, _> = fetch::json(&state_address(&level)).await;
    let Some(app) = app.upgrade() else {
        return;
    };
    let mut app = app.borrow_mut();
    match read {
        Ok(battle) => {
            let now_ms = window.performance().map_or(0.0, |clock| clock.now());
            app.show_battle(battle, now_ms);
        }
        Err(error) => app
            .hud
            .show_connection_problem(&format!("Cannot read the battle: {error}")),
    }
}

/// Resolves after `milliseconds`.
async fn sleep_ms(window: &Window, milliseconds: u32) {
    let delay = i32::try_from(milliseconds).unwrap_or(i32::MAX);
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        // A refused timer resolves never; the caller's loop then waits for the page to close.
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, delay);
    });
    // The promise only resolves.
    let _ = JsFuture::from(promise).await;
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
    /// Shows `battle`, read at `now_ms`: the grid when it changed, a slide for each token whose
    /// square changed, the labels, turn, errors and feed.
    fn show_battle(&mut self, battle: BattleView, now_ms: f64) {
        let grid_changed = self.battle.as_ref().map(|shown| &shown.grid) != Some(&battle.grid);
        if grid_changed {
            self.overlay.set_grid(&self.gpu.device, &battle.grid);
        }
        let mut motions = BTreeMap::new();
        for combatant in &battle.combatants {
            let to = battle.grid.square_centre_m(combatant.col, combatant.row);
            let motion = match self.motions.get(&combatant.id) {
                Some(motion) if motion.to == to => *motion,
                Some(motion) => Motion {
                    from: motion.at(now_ms),
                    to,
                    started_ms: now_ms,
                },
                None => Motion {
                    from: to,
                    to,
                    started_ms: now_ms,
                },
            };
            motions.insert(combatant.id.clone(), motion);
        }
        self.motions = motions;
        self.hud.set_battle(&battle);
        self.battle = Some(battle);
        self.tokens_stale = true;
    }

    /// Builds the tokens at their places at `now_ms` when they moved, and returns each
    /// combatant's point for its label.
    fn place_tokens(&mut self, now_ms: f64) -> BTreeMap<String, [f32; 3]> {
        let anchors: BTreeMap<String, [f32; 3]> = self
            .motions
            .iter()
            .map(|(id, motion)| (id.clone(), motion.at(now_ms)))
            .collect();
        let moving = self.motions.values().any(|motion| motion.moving(now_ms));
        if let (true, Some(battle)) = (self.tokens_stale || moving, &self.battle) {
            let tokens: Vec<Token> = battle
                .combatants
                .iter()
                .filter_map(|combatant| {
                    Some(Token {
                        centre: *anchors.get(&combatant.id)?,
                        side: combatant.side,
                        fallen: combatant.hit_points <= 0,
                        active: battle.active.as_ref() == Some(&combatant.id),
                    })
                })
                .collect();
            self.overlay
                .set_tokens(&self.gpu.device, battle.grid.square_m, &tokens);
        }
        // A frame that moved tokens is followed by one more, which lays them at rest.
        self.tokens_stale = moving;
        anchors
    }

    /// Asks the host for dev action `route` on this level, then reads the battle again.
    fn dev_action(&self, route: &'static str) {
        let (app, window) = (self.this.clone(), self.window.clone());
        let address = dev_address(route, &self.level.id);
        spawn_local(async move {
            let reply: Result<DevReply, _> = fetch::post_json(&address).await;
            if let Err(error) = &reply
                && let Some(app) = app.upgrade()
            {
                app.borrow()
                    .hud
                    .show_connection_problem(&format!("The host refused: {error}"));
                return;
            }
            refresh_battle(&app, &window).await;
        });
    }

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
        let anchors = self.place_tokens(now_ms);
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
        self.hud.place_labels(&camera, css.0, css.1, &anchors);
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
            "KeyP" => self.dev_action(path::PAUSE),
            "KeyN" => self.dev_action(path::STEP),
            "KeyR" => self.dev_action(path::RESET),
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
