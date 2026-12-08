//! The page: it checks for WebGPU, reads the level list and the fight the host holds on the chosen
//! level (`?level=<id>`, else the first), draws them every animation frame and turns pointer input
//! into camera moves. Keys: C toggles the roof cutaway over the battle area, G the height marks, F
//! the performance panel, Alt+1, Alt+3 and Alt+0 lock the frame rate at 24 or 30 frames a second
//! or unlock it (also `?fps=24|30|0`, kept in the address), and P, N and R pause the battle's paced
//! ticks, play the next turn and restart it (the host's dev actions). The camera follows the fight
//! (`director`): V toggles the follow, Home frames the whole battle, Tab the next combatant and 1
//! to 9 a combatant by initiative; a drag, pan or zoom holds it for the resume delay, and a
//! Shift-drag only turns it. The scene is drawn in linear light into an off-screen picture
//! (`post`); the camera motion blur (`motion_blur`) blurs it by a film shutter's angle, then the
//! grid, marks and effects are drawn on it, and the post pass adds the tilt-shift and the colour
//! grade onto the screen. T toggles the tilt-shift, K opens the colour grade's panel section and
//! M the motion blur's; their settings are in the panel and the address (`look`), over the scene
//! manifest's. The settings panel adjusts the follow and the look. The page reads the battle
//! again at the
//! host's tick pace; each combatant is a stand-in figure (`figures`) that walks its move square
//! by square and lunges at the target of its attacks (`motion`). It never decides anything about
//! the fight.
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

use crate::audio_cues::Anchor;
use crate::audio_mixer::BattleAudio;
use crate::camera::{CameraFrame, OrbitCamera};
use crate::cinema::Cinema;
use crate::controls::{Button, Choice, ControlPanel, Slider, Toggle};
use crate::dice_stage::{DiceStage, TrayTarget};
use crate::director::{Director, Focus};
use crate::effects::{EYE_SHARE, Effects, eye_point};
use crate::feel::{FeelEvent, FeelSettings};
use crate::fetch;
use crate::figures::{Figure, Pose, add_figure, height_m};
use crate::follow::{Framing, framing};
use crate::grade;
use crate::grid_glow::{GlowEvent, GridGlow, Hold};
use crate::hud::{Hud, show_message};
use crate::intro_page::IntroPlayer;
use crate::look::{
    feel_from_query, grade_from_query, grade_query, shutter_from_query, shutter_query,
    tilt_from_query, tilt_query,
};
use crate::motion::{
    LUNGE_MS, Lunge, Walk, attacks_before_moving, heading_between, moves_after, space_centre,
};
use crate::motion_blur::{Exposure, MotionBlur};
use crate::overlay::Overlay;
use crate::pacing::{Due, FrameLock, Pacer};
use crate::perf::PerfPanel;
use crate::pick::square_under;
use crate::post::{Finish, PostPass, SCENE_FORMAT, Source};
use crate::shutter::{self, ShutterSettings};
use crate::splat::{Cutaway, SplatLevel, depth_target};
use crate::turn_order_page::TurnOrderPanel;
use crate::vfx_play::Place;
use crate::vfx_stage::{DrawTargets, FigureState, VfxStage, load_library};
use crate::wire::{
    BattleView, CombatantView, CoverView, CutawaySettings, DevReply, FeedLine, FollowSettings,
    GradeSettings, InspectView, LevelEntry, LevelList, Side, TiltShiftSettings, Tonemap,
    dev_address, inspect_address, path, state_address,
};
use countersplat_render::camera::Mat4;

/// What the inspect mode shows before it points at a square.
const INSPECT_HINT: &str = "Inspect: point at a square";
/// The canvas's element id in `index.html`.
const CANVAS_ID: &str = "battlefield";
const NO_WEBGPU: &str = "This battlefield needs WebGPU. Open it in a recent Chrome or Edge on a \
desktop computer, with hardware acceleration on.";
/// Pixels of drag before a press counts as a drag, so a click does not nudge the camera.
const DRAG_START_PX: f32 = 2.0;
/// The eye stays at least this far above the floor, or above the cutaway's cut while it is on, in
/// metres.
const EYE_CLEARANCE_M: f32 = 0.5;
/// The camera's nearest distance, and its farthest past the battle's span, in metres.
const NEAREST_M: f32 = 2.0;
const FARTHEST_SPANS: f32 = 2.5;
const FARTHEST_EXTRA_M: f32 = 20.0;
/// The framed point stands this high above a combatant's floor (about its middle), in metres.
const FRAMED_HEIGHT_M: f32 = 0.9;
/// A label stands this far above its figure's head, in metres.
const LABEL_ABOVE_HEAD_M: f32 = 0.15;
/// The rules' event name of an attack roll, whose attacker lunges at its target.
const ATTACK_EVENT: &str = "attack_roll";
/// How often the battle is read when the host has not said its pace yet, in milliseconds.
const DEFAULT_POLL_MS: u32 = 1200;
/// The page address's frame-rate lock parameter.
const LOCK_PARAMETER: &str = "fps";
/// The page address's opening parameter: `0` turns the battle's opening off.
const INTRO_PARAMETER: &str = "intro";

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
    /// When the grid's golden lines show, dim and ripple (`grid_glow`).
    glow: GridGlow,
    hud: Hud,
    perf: PerfPanel,
    pacer: Pacer,
    /// The roof cutaway over the battle area (none without a fight), and whether it is on.
    cutaway: Option<Cutaway>,
    cutaway_on: bool,
    camera: OrbitCamera,
    director: Director,
    controls: ControlPanel,
    camera_controls: Option<CameraControls>,
    /// The camera's feel, the stage's clock and the floating numbers.
    cinema: Cinema,
    /// The battle's sound (`audio_mixer`); `None` when the page refused its controls.
    audio: Option<BattleAudio>,
    post: PostPass,
    motion_blur: MotionBlur,
    tilt: TiltShiftSettings,
    tilt_controls: Option<TiltControls>,
    grade: GradeSettings,
    grade_controls: Option<GradeControls>,
    shutter: ShutterSettings,
    shutter_controls: Option<ShutterControls>,
    /// The last frame's view-projection and when it was drawn, for the motion blur.
    previous_view: Option<(Mat4, f64)>,
    /// Where each figure stood and faced on the last frame drawn, by id, for its motion.
    figures_drawn: BTreeMap<String, ([f32; 3], f32)>,
    /// The newest feed event before the active combatant's turn began.
    turn_started_seq: u64,
    /// The newest battle read from the host.
    battle: Option<BattleView>,
    /// Each combatant's figure movement, by id.
    movers: BTreeMap<String, Mover>,
    /// The newest feed event the figures have acted out.
    acted_seq: u64,
    /// Whether the figures must be built again on the next frame.
    figures_stale: bool,
    /// The lines of fire, areas and inspected square shown, and whether the overlay holds any.
    effects: Effects,
    effects_drawn: bool,
    /// The spell effects, missiles and figure pictures (`vfx_stage`).
    stage: VfxStage,
    /// The dice tray's moments over the finished picture (`dice_stage`).
    dice: DiceStage,
    /// Whether the inspect mode is on (I), and the pointer's place on the canvas in CSS pixels.
    inspecting: bool,
    pointer: Option<[f32; 2]>,
    /// The app itself, for the dev actions keys start.
    this: Weak<RefCell<App>>,
    drag: Option<(Drag, f32, f32, bool)>,
    frames: u32,
    frames_since_ms: f64,
    frames_per_second: f32,
    /// Pointer and wheel listeners, kept for the page's life.
    listeners: Vec<Closure<dyn FnMut(web_sys::Event)>>,
    /// The battle's opening, its setting and the turn-order tracker (`intro_page`,
    /// `turn_order_page`).
    intro: IntroPlayer,
    intro_toggle: Option<Toggle>,
    ladder: TurnOrderPanel,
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
    let splats = SplatLevel::load(&gpu.device, &gpu.queue, SCENE_FORMAT, &level)
        .await
        .map_err(|error| format!("{}: {error}", level.name))?;
    let mut overlay = Overlay::new(&gpu.device, SCENE_FORMAT);
    let hud = Hud::new(document, &list.levels, &level).ok_or("the page refused the panel")?;
    let perf =
        PerfPanel::new(document, lock, gpu.timestamps).ok_or("the page refused the panel")?;
    let cutaway = battle.as_ref().ok().map(|battle| {
        let settings: CutawaySettings = battle
            .scene
            .as_ref()
            .and_then(|scene| scene.cutaway)
            .unwrap_or_default();
        Cutaway::over_grid(&battle.grid, settings.clip_height_m, settings.margin_m)
    });
    let follow: FollowSettings = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref())
        .and_then(|scene| scene.follow)
        .unwrap_or_default();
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
            let mut camera = OrbitCamera::new(centre, span_m * 1.1 + 4.0, span_m * 20.0 + 300.0);
            camera.set_distance_range(NEAREST_M, span_m * FARTHEST_SPANS + FARTHEST_EXTRA_M);
            camera
        }
        Err(error) => {
            hud.set_problem(&format!("{}: no fight ({error})", level.name));
            OrbitCamera::new([0.0, 0.0, 0.0], 20.0, 1000.0)
        }
    };
    let director = Director::new(follow, camera.distance_m());
    let mut controls = ControlPanel::new(document).ok_or("the page refused the panel")?;
    let camera_controls = CameraControls::new(&mut controls, follow);
    let scene = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref());
    let address = |key: &str| query.as_ref().and_then(|query| query.get(key));
    let tilt = tilt_from_query(
        scene.and_then(|scene| scene.tilt_shift).unwrap_or_default(),
        address,
    );
    let grade = grade_from_query(
        scene.and_then(|scene| scene.grade).unwrap_or_default(),
        address,
    );
    let shutter = shutter_from_query(ShutterSettings::default(), address);
    let tilt_controls = TiltControls::new(&mut controls, &tilt);
    let grade_controls = GradeControls::new(&mut controls, &grade);
    let shutter_controls = ShutterControls::new(&mut controls, &shutter);
    let cinema = Cinema::new(
        document,
        &mut controls,
        feel_from_query(FeelSettings::default(), address),
    );
    let audio = BattleAudio::new(document, &mut controls, &level.id);
    let post = PostPass::new(&gpu.device, gpu.view_format);
    let motion_blur = MotionBlur::new(&gpu.device);
    let mut stage = VfxStage::new(&gpu.device, &level.id);
    let dice = DiceStage::new(
        &gpu.device,
        &gpu.queue,
        document,
        gpu.view_format,
        &level.id,
    );
    let intro_on = address(INTRO_PARAMETER).as_deref() != Some("0");
    let intro_toggle = controls
        .section("Opening")
        .and_then(|section| controls.toggle(&section, "Play the opening", intro_on));
    let mut intro = IntroPlayer::new(document, &level.id, &level.name, intro_on)
        .ok_or("the page refused the panel")?;
    let mut ladder = TurnOrderPanel::new(document).ok_or("the page refused the panel")?;
    match load_library().await {
        Ok(library) => {
            intro.set_art(library.manifest.sprites.clone());
            ladder.set_art(library.manifest.sprites.clone());
            stage.set_library(&gpu.device, &gpu.queue, library);
        }
        Err(error) => hud.set_problem(&format!("No effects or figure art: {error}")),
    }
    let app = Rc::new(RefCell::new(App {
        window: window.clone(),
        canvas: canvas.clone(),
        gpu,
        level,
        splats,
        overlay,
        glow: GridGlow::default(),
        hud,
        perf,
        pacer: Pacer::new(lock),
        cutaway,
        cutaway_on: true,
        camera,
        director,
        controls,
        camera_controls,
        post,
        motion_blur,
        tilt,
        tilt_controls,
        grade,
        grade_controls,
        shutter,
        shutter_controls,
        previous_view: None,
        figures_drawn: BTreeMap::new(),
        turn_started_seq: 0,
        battle: None,
        movers: BTreeMap::new(),
        acted_seq: 0,
        figures_stale: false,
        effects: Effects::default(),
        effects_drawn: false,
        stage,
        dice,
        cinema,
        audio,
        inspecting: false,
        pointer: None,
        this: Weak::new(),
        drag: None,
        frames: 0,
        frames_since_ms: 0.0,
        frames_per_second: 0.0,
        listeners: Vec::new(),
        intro,
        intro_toggle,
        ladder,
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
    let level_id = app.borrow().level.id.clone();
    let (moved_app, moved_window) = (Rc::downgrade(&app), window.clone());
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        let (app, window) = (moved_app.clone(), moved_window.clone());
        spawn_local(async move { refresh_battle(&app, &window).await });
    });
    crate::timeline::start_bar(document, &window, &level_id, refresh)?;
    crate::finisher_play::start(document, &window, &level_id)?;
    spawn_local(poll_battle(Rc::downgrade(&app), window.clone()));
    start_frames(app, &window)
}

/// How a combatant's figure moves: its walk, its newest lunge and the way it faces.
#[derive(Clone, Debug, PartialEq)]
struct Mover {
    walk: Walk,
    lunge: Option<Lunge>,
    /// Radians about the vertical; 0 faces +Z.
    heading: f32,
}

impl Mover {
    /// Where the figure stands at `now_ms`, lunge included.
    fn at(&self, now_ms: f64) -> [f32; 3] {
        let position = self.walk.at(now_ms);
        let lunge = self.lunge.map_or([0.0; 3], |lunge| lunge.offset(now_ms));
        std::array::from_fn(|axis| position[axis] + lunge[axis])
    }

    fn animating(&self, now_ms: f64) -> bool {
        self.walk.moving(now_ms) || self.lunge.is_some_and(|lunge| lunge.active(now_ms))
    }

    /// Turns the figure toward its lunge or along its walk at `now_ms`.
    fn turn(&mut self, now_ms: f64) {
        if let Some(lunge) = self.lunge.filter(|lunge| lunge.active(now_ms)) {
            self.heading = lunge.heading;
        } else if self.walk.moving(now_ms)
            && let Some(heading) = self.walk.heading(now_ms)
        {
            self.heading = heading;
        }
    }
}

/// How `combatant` stands: dead, down (unconscious or dying), prone or standing.
fn pose_of(combatant: &CombatantView) -> Pose {
    let has = |key: &str| {
        combatant
            .conditions
            .iter()
            .any(|condition| condition == key)
    };
    if has("dead") {
        Pose::Dead
    } else if combatant.hit_points <= 0 || has("unconscious") {
        Pose::Down
    } else if has("prone") {
        Pose::Prone
    } else {
        Pose::Standing
    }
}

/// The camera section of the settings panel.
struct CameraControls {
    follow: Toggle,
    glide: Slider,
    resume: Slider,
    margin: Slider,
}

impl CameraControls {
    fn new(panel: &mut ControlPanel, settings: FollowSettings) -> Option<Self> {
        let section = panel.section("Camera")?;
        Some(Self {
            follow: panel.toggle(&section, "Follow (V)", settings.enabled)?,
            glide: panel.slider(&section, "Glide s", (0.2, 2.5, 0.05), 2, settings.glide_s)?,
            resume: panel.slider(&section, "Resume s", (1.0, 15.0, 0.5), 1, settings.resume_s)?,
            margin: panel.slider(&section, "Margin m", (0.0, 8.0, 0.25), 2, settings.margin_m)?,
        })
    }

    fn read(&self) -> FollowSettings {
        FollowSettings {
            enabled: self.follow.on(),
            glide_s: self.glide.value(),
            resume_s: self.resume.value(),
            margin_m: self.margin.value(),
        }
    }

    fn show(&self, settings: FollowSettings) {
        self.follow.set(settings.enabled);
        self.glide.set(settings.glide_s);
        self.resume.set(settings.resume_s);
        self.margin.set(settings.margin_m);
    }
}

/// The tilt-shift section of the settings panel.
struct TiltControls {
    enabled: Toggle,
    centre: Slider,
    height: Slider,
    feather: Slider,
    blur: Slider,
    angle: Slider,
    auto_focus: Toggle,
}

impl TiltControls {
    fn new(panel: &mut ControlPanel, look: &TiltShiftSettings) -> Option<Self> {
        let section = panel.section("Tilt-shift")?;
        Some(Self {
            enabled: panel.toggle(&section, "On (T)", look.enabled)?,
            centre: panel.slider(&section, "Centre", (0.0, 1.0, 0.01), 2, look.centre)?,
            height: panel.slider(&section, "Band", (0.0, 0.8, 0.01), 2, look.height)?,
            feather: panel.slider(&section, "Feather", (0.0, 0.6, 0.01), 2, look.feather)?,
            blur: panel.slider(&section, "Blur px", (0.0, 40.0, 0.5), 1, look.blur_px)?,
            angle: panel.slider(&section, "Angle", (-60.0, 60.0, 1.0), 0, look.angle_deg)?,
            auto_focus: panel.toggle(&section, "Auto focus", look.auto_focus)?,
        })
    }

    fn read(&self) -> TiltShiftSettings {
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
    fn new(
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
    fn show(&mut self, key: &str) {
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
struct GradeControls {
    section: web_sys::Element,
    preset: PresetChoice,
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
    copy: Button,
}

impl GradeControls {
    fn new(panel: &mut ControlPanel, grade: &GradeSettings) -> Option<Self> {
        let section = panel.section("Colour grade (K)")?;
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
    fn read(&mut self) -> GradeSettings {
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

    fn show(&self, grade: &GradeSettings) {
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

/// The motion-blur section of the settings panel (M opens and closes it).
struct ShutterControls {
    section: web_sys::Element,
    preset: PresetChoice,
    enabled: Toggle,
    angle: Slider,
    samples: Slider,
    show_velocity: Toggle,
}

impl ShutterControls {
    fn new(panel: &mut ControlPanel, settings: &ShutterSettings) -> Option<Self> {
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
    fn read(&mut self) -> ShutterSettings {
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
pub(crate) async fn sleep_ms(window: &Window, milliseconds: u32) {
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
    /// Shows `battle`, read at `now_ms`: the grid when it changed, the figures' walks along the
    /// moves and their lunges at the attacks the feed shows since the last read, the labels,
    /// turn, errors and feed.
    fn show_battle(&mut self, mut battle: BattleView, now_ms: f64) {
        // The state leaves the grid's drape out; the level list carries it.
        battle.grid.drape_cm.clone_from(&self.level.drape_cm);
        let grid_changed = self.battle.as_ref().map(|shown| &shown.grid) != Some(&battle.grid);
        if grid_changed {
            self.overlay.set_grid(&self.gpu.device, &battle.grid);
            let event = self.glow.reveal(&battle.grid, now_ms);
            self.record_glow(event);
        }
        let newest_seq = battle.feed.last().map_or(0, |line| line.seq);
        // A restarted battle counts its events from 1 again: nothing of it is acted out twice.
        let fresh: Vec<_> = if newest_seq < self.acted_seq {
            self.effects.clear_marks();
            self.stage.clear();
            if let Some(audio) = &mut self.audio {
                audio.clear();
            }
            Vec::new()
        } else {
            battle
                .feed
                .iter()
                .filter(|line| line.seq > self.acted_seq)
                .collect()
        };
        let active_changed =
            self.battle.as_ref().map(|shown| &shown.active) != Some(&battle.active);
        if active_changed || newest_seq < self.acted_seq {
            self.turn_started_seq = if newest_seq < self.acted_seq {
                0
            } else {
                self.acted_seq
            };
        }
        self.acted_seq = newest_seq;
        let grid = &battle.grid;
        let place = |combatant: &CombatantView| {
            space_centre(grid, combatant.col, combatant.row, combatant.size)
        };
        let middle_of = |side: Side| {
            let points: Vec<[f32; 3]> = battle
                .combatants
                .iter()
                .filter(|combatant| combatant.side == side)
                .map(place)
                .collect();
            let count = points.len().max(1) as f32;
            std::array::from_fn::<f32, 3, _>(|axis| {
                points.iter().map(|point| point[axis]).sum::<f32>() / count
            })
        };
        let mut movers = BTreeMap::new();
        for combatant in &battle.combatants {
            let to = place(combatant);
            let mover = match self.movers.remove(&combatant.id) {
                Some(mover) if mover.walk.destination() == to => mover,
                Some(mover) => {
                    // The newest move it made since the last read, square by square.
                    let squares: Vec<[f32; 3]> = fresh
                        .iter()
                        .rev()
                        .find(|line| {
                            line.actor.as_ref() == Some(&combatant.id) && !line.path.is_empty()
                        })
                        .map(|line| {
                            line.path
                                .iter()
                                .map(|&[col, row]| space_centre(grid, col, row, combatant.size))
                                .collect()
                        })
                        .unwrap_or_default();
                    let walked = squares.len();
                    let mut points = squares;
                    if points.last() != Some(&to) {
                        points.push(to);
                    }
                    // An attack made before the move is acted out first: the walk waits for its
                    // lunge.
                    let walk_ms = if attacks_before_moving(&fresh, &combatant.id, ATTACK_EVENT) {
                        now_ms + LUNGE_MS
                    } else {
                        now_ms
                    };
                    if let Some(audio) = self.audio.as_mut().filter(|_| walked > 0) {
                        audio.walk(&combatant.id, walk_ms, walked);
                    }
                    Mover {
                        walk: Walk::along(mover.at(now_ms), &points, walk_ms),
                        lunge: None,
                        heading: mover.heading,
                    }
                }
                None => {
                    let foes = match combatant.side {
                        Side::Heroes => Side::Enemies,
                        Side::Enemies => Side::Heroes,
                    };
                    Mover {
                        walk: Walk::still(to),
                        lunge: None,
                        heading: heading_between(to, middle_of(foes)).unwrap_or(0.0),
                    }
                }
            };
            movers.insert(combatant.id.clone(), mover);
        }
        // Each attack since the last read: the attacker lunges at its target from where both stood
        // then. One that moves later in the read lunges at once, before its walk; otherwise it
        // lunges once it has walked.
        for (index, line) in fresh.iter().enumerate() {
            if line.kind != ATTACK_EVENT {
                continue;
            }
            let (Some(attacker), Some(target)) = (&line.actor, &line.target) else {
                continue;
            };
            let stood = |id: &str| {
                let walk = &movers.get(id)?.walk;
                Some(if moves_after(&fresh, index, id) {
                    (walk.at(now_ms), now_ms)
                } else {
                    (walk.destination(), walk.finished_ms().max(now_ms))
                })
            };
            let (Some((from, started_ms)), Some((aim, _))) = (stood(attacker), stood(target))
            else {
                continue;
            };
            if let (Some(mover), Some(heading)) =
                (movers.get_mut(attacker), heading_between(from, aim))
            {
                mover.lunge = Some(Lunge {
                    heading,
                    started_ms,
                });
            }
        }
        // Each line of fire and area since the last read, from where its creatures stood then: a
        // creature that moves later in the read is still where its walk starts, and the mark shows
        // at once; otherwise it shows once its actor has walked.
        let combatants: BTreeMap<&str, &CombatantView> = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.as_str(), combatant))
            .collect();
        // The first read only places the figures: its events happened before the page opened.
        let marked = if self.battle.is_some() {
            &fresh[..]
        } else {
            &[]
        };
        for (index, line) in marked.iter().enumerate() {
            let stood = |id: &str| {
                let mover = movers.get(id)?;
                let size = combatants.get(id)?.size;
                Some(if moves_after(marked, index, id) {
                    (eye_point(mover.walk.at(now_ms), size), size, now_ms)
                } else {
                    let walked_ms = mover.walk.finished_ms().max(now_ms);
                    (eye_point(mover.walk.destination(), size), size, walked_ms)
                })
            };
            let actor = line.actor.as_deref().and_then(stood);
            for shot in &line.shots {
                if let (Some((from, _, started_ms)), Some((to, size, _))) =
                    (actor, stood(&shot.target))
                {
                    self.effects
                        .add_shot(from, to, height_m(size), shot.cover, started_ms);
                }
            }
            if let Some(area) = &line.area {
                let started_ms = actor.map_or(now_ms, |(_, _, started_ms)| started_ms);
                self.effects.add_area(area.clone(), started_ms);
            }
            let place_of = |id: &str| {
                let (eye, size, ready_ms) = stood(id)?;
                let height_m = height_m(size);
                let base = [eye[0], eye[1] - height_m * EYE_SHARE, eye[2]];
                Some((
                    Place {
                        base,
                        eye,
                        height_m,
                    },
                    ready_ms,
                ))
            };
            self.stage.stage(line, grid, &place_of, now_ms);
        }
        self.movers = movers;
        if active_changed && let Some(square) = self.effects.inspected() {
            self.ask_inspect(square);
        }
        // The sound reads the landings before the camera's feel takes them.
        if let Some(audio) = &mut self.audio {
            let heard: &[&FeedLine] = if self.battle.is_some() { &fresh } else { &[] };
            audio.read(heard, &battle, self.stage.landings(), now_ms);
        }
        self.cinema.observe(
            self.battle.as_ref(),
            &battle,
            &fresh,
            &mut self.stage,
            now_ms,
        );
        self.hud.set_battle(&battle);
        // The opening announces the first turn itself; later turns sweep in.
        let quiet = self.intro.is_playing() || battle.opening.is_some();
        self.ladder.show(&battle, quiet);
        self.intro.offer(
            &battle,
            now_ms,
            &mut self.director,
            &self.ladder,
            &mut self.dice,
        );
        self.dice.offer(&battle, now_ms);
        self.battle = Some(battle);
        self.figures_stale = true;
    }

    /// Builds the figures at their places at `now_ms` when they move, and returns each
    /// combatant's label point above its head.
    fn place_figures(&mut self, now_ms: f64) -> BTreeMap<String, [f32; 3]> {
        let animating = self.movers.values().any(|mover| mover.animating(now_ms));
        for mover in self.movers.values_mut() {
            mover.turn(now_ms);
        }
        let mut anchors = BTreeMap::new();
        let Some(battle) = &self.battle else {
            return anchors;
        };
        let mut triangles = Vec::new();
        let mut previous: Vec<[f32; 3]> = Vec::new();
        let mut moved = false;
        let mut pictured = Vec::new();
        for combatant in &battle.combatants {
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            let base = mover.at(now_ms);
            let pose = pose_of(combatant);
            let top = match pose {
                Pose::Standing => height_m(combatant.size),
                _ => height_m(combatant.size) * 0.3,
            };
            anchors.insert(
                combatant.id.clone(),
                [base[0], base[1] + top + LABEL_ABOVE_HEAD_M, base[2]],
            );
            pictured.push(FigureState {
                id: &combatant.id,
                kind: &combatant.kind,
                base,
                heading: mover.heading,
                size: combatant.size,
                side: combatant.side,
                pose,
                conditions: &combatant.conditions,
            });
            if self.figures_stale || animating {
                let figure = Figure {
                    base,
                    heading: mover.heading,
                    size: combatant.size,
                    side: combatant.side,
                    active: battle.active.as_ref() == Some(&combatant.id),
                    pose,
                    body: !self
                        .stage
                        .has_art(&combatant.id, &combatant.kind, combatant.size),
                };
                let first = triangles.len();
                add_figure(&mut triangles, &figure, battle.grid.square_m);
                // The same figure where it stood on the last frame, for its motion.
                let now = (base, mover.heading);
                let then = self.figures_drawn.insert(combatant.id.clone(), now);
                moved |= then.is_some_and(|then| then != now);
                let (base, heading) = then.unwrap_or(now);
                let mut before = Vec::new();
                add_figure(
                    &mut before,
                    &Figure {
                        base,
                        heading,
                        ..figure
                    },
                    battle.grid.square_m,
                );
                let before = if before.len() == triangles.len() - first {
                    &before[..]
                } else {
                    &triangles[first..]
                };
                previous.extend(
                    before
                        .iter()
                        .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
                );
            }
        }
        if self.figures_stale || animating {
            self.overlay
                .set_figures(&self.gpu.device, &triangles, &previous);
        }
        self.stage.set_figures(&pictured, now_ms);
        // A frame that moved figures is followed by one more, which lays them at rest with no
        // motion left in the velocity buffer.
        self.figures_stale = animating || moved;
        anchors
    }

    /// What holds the screen now: the battle's end, or the scan loading, a dice moment, the opening
    /// or a finisher.
    fn grid_hold(&self) -> Hold {
        if self
            .battle
            .as_ref()
            .is_some_and(|battle| battle.phase == "ended" || battle.winner.is_some())
        {
            return Hold::Ended;
        }
        let document = self.window.document();
        let dice = document
            .as_ref()
            .and_then(Document::body)
            .is_some_and(|body| body.class_list().contains("dice-moment"));
        let finisher = document
            .as_ref()
            .and_then(|document| document.query_selector(".finisher-on").ok().flatten())
            .is_some();
        let opening = self.intro.is_playing()
            || self
                .battle
                .as_ref()
                .is_some_and(|battle| battle.opening.is_some());
        // The lines wait for the scan: until its first splats are in, the table is not shown.
        let loading = self.splats.resident_splats() == 0;
        if finisher || opening || loading {
            Hold::Moment
        } else if dice {
            Hold::Dice
        } else {
            Hold::Clear
        }
    }

    /// Adds a grid transition to the effect log, as a `feel:grid:...` recipe.
    fn record_glow(&mut self, event: GlowEvent) {
        self.stage.record_feel(vec![FeelEvent {
            kick: event.recipe,
            part: "grid",
            start: true,
            at_ms: event.at_ms,
            duration_ms: event.duration_ms,
            trauma: 0.0,
        }]);
    }

    /// Moves the camera toward its director's goal for `now_ms`, on a view `aspect` wide, and
    /// keeps its eye above the floor and the cut.
    fn drive_camera(&mut self, now_ms: f64, aspect: f32) {
        let goal = self.camera_goal(now_ms);
        let camera = &self.camera;
        let fit = |radius_m: f32| camera.fit_distance(radius_m, aspect);
        if let Some((target, distance_m)) =
            self.director
                .step(goal, camera.target(), camera.distance_m(), fit, now_ms)
        {
            self.camera.set_target(target);
            self.camera.set_distance_m(distance_m);
        }
        let lowest_eye_m = match (&self.cutaway, &self.battle) {
            (Some(cutaway), _) if self.cutaway_on => cutaway.ceiling_y_m + EYE_CLEARANCE_M,
            (_, Some(battle)) => {
                let floors = battle.grid.heights.iter().flatten();
                floors.fold(battle.grid.origin_m[1], |high, floor| high.max(*floor))
                    + EYE_CLEARANCE_M
            }
            _ => f32::NEG_INFINITY,
        };
        self.camera.set_lowest_eye(lowest_eye_m);
    }

    /// What the camera should frame at `now_ms`; `None` leaves it where it is.
    fn camera_goal(&mut self, now_ms: f64) -> Option<Framing> {
        let margin_m = self.director.settings().margin_m;
        let focus = self.director.current(now_ms).clone();
        let battle = self.battle.as_ref()?;
        let point = |id: &str, at: Option<[f32; 3]>| {
            let mover = self.movers.get(id)?;
            let position = at.unwrap_or_else(|| mover.at(now_ms));
            Some([position[0], position[1] + FRAMED_HEIGHT_M, position[2]])
        };
        match focus {
            Focus::Free => None,
            Focus::Battle => {
                let grid = &battle.grid;
                let corner = |col: u16, row: u16| {
                    [
                        grid.origin_m[0] + f32::from(col) * grid.square_m,
                        grid.origin_m[1],
                        grid.origin_m[2] + f32::from(row) * grid.square_m,
                    ]
                };
                framing(&[corner(0, 0), corner(grid.cols, grid.rows)], 0.0)
            }
            Focus::Combatant(id) => framing(&[point(&id, None)?], margin_m),
            Focus::Follow => {
                let active = battle.active.as_deref()?;
                let mover = self.movers.get(active)?;
                let mut points = vec![
                    point(active, None)?,
                    point(active, Some(mover.walk.destination()))?,
                ];
                // The target of its newest action this turn (an attack, a spell).
                let aimed_at = battle
                    .feed
                    .iter()
                    .rev()
                    .filter(|line| line.seq > self.turn_started_seq)
                    .find(|line| line.actor.as_deref() == Some(active) && line.target.is_some())
                    .and_then(|line| line.target.as_deref());
                if let Some(target) = aimed_at.and_then(|target| point(target, None)) {
                    points.push(target);
                }
                framing(&points, margin_m)
            }
        }
    }

    /// The next combatant after the one in focus (or the active one), in the battle's order.
    fn next_combatant(&self) -> Option<String> {
        let battle = self.battle.as_ref()?;
        let current = match self.director.focus() {
            Focus::Combatant(id) => Some(id.as_str()),
            _ => battle.active.as_deref(),
        };
        let ids: Vec<&str> = battle
            .combatants
            .iter()
            .map(|combatant| combatant.id.as_str())
            .collect();
        let index = current.and_then(|current| ids.iter().position(|id| *id == current));
        let next = index.map_or(0, |index| (index + 1) % ids.len().max(1));
        ids.get(next).map(|id| (*id).to_owned())
    }

    fn now_ms(&self) -> f64 {
        self.window.performance().map_or(0.0, |clock| clock.now())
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
        if self.controls.take_changed() {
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
            if let Some(controls) = &self.camera_controls {
                self.director.set_settings(controls.read());
            }
            if let Some(controls) = &self.tilt_controls {
                let tilt = controls.read();
                if tilt != self.tilt {
                    self.tilt = tilt;
                    remember(&self.window, &tilt_query(&tilt));
                }
            }
            if let Some(controls) = &mut self.grade_controls {
                let grade = controls.read();
                if grade != self.grade {
                    self.grade = grade;
                    remember(&self.window, &grade_query(&grade));
                }
            }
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
        }
        if self
            .grade_controls
            .as_ref()
            .is_some_and(|controls| controls.copy.take_pressed())
        {
            self.copy_look();
        }
        self.intro
            .frame(now_ms, &mut self.director, &self.ladder, &mut self.dice);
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
        // Figures, effects and the follow run on the stage's clock, which a hit-stop or a death
        // beat slows (`cinema`); the frame pacing and the motion blur keep the page's.
        let stage_ms = self
            .cinema
            .advance(now_ms, &mut self.director, &mut self.stage);
        self.drive_camera(stage_ms, width as f32 / height.max(1) as f32);
        let camera = self.cinema.film(self.camera.frame(width, height));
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
        let anchors = self.place_figures(stage_ms);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.perf.begin_gpu(&self.gpu.device, &mut encoder, now_ms);
        let cutaway = self.cutaway.as_ref().filter(|_| self.cutaway_on);
        let pictures = self.post.pictures(&self.gpu.device, width, height);
        let velocity = self.motion_blur.velocity_target(
            &self.gpu.device,
            (width, height),
            &self.gpu.depth,
            &pictures.scene,
        );
        self.splats.draw(
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            cutaway,
        );
        self.perf.mark_gpu(&mut encoder, "splats");
        let view_projection = camera.view_projection();
        let (previous, elapsed_ms) = self
            .previous_view
            .map_or((view_projection, 0.0), |(matrix, at_ms)| {
                (matrix, now_ms - at_ms)
            });
        self.previous_view = Some((view_projection, now_ms));
        let exposure = Exposure {
            frame: &camera,
            previous: &previous,
            share: self
                .shutter
                .exposure_share(self.pacer.lock().interval_ms(), elapsed_ms),
            samples: self.shutter.samples,
            show_velocity: self.shutter.show_velocity,
        };
        let blurring = self.shutter.active()
            && self
                .motion_blur
                .write_velocity(&self.gpu.queue, &mut encoder, &exposure);
        self.overlay.set_camera(&self.gpu.queue, &camera, &previous);
        self.overlay.draw_figures(
            &mut encoder,
            &pictures.scene,
            &velocity,
            &self.gpu.depth,
            !blurring,
        );
        self.perf.mark_gpu(&mut encoder, "figures");
        let targets = DrawTargets {
            colour: &pictures.scene,
            velocity: &velocity,
            depth: &self.gpu.depth,
        };
        self.stage
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        let logged_before = self.stage.logged().len();
        self.stage
            .draw(&self.gpu.device, &mut encoder, &targets, stage_ms);
        self.perf.mark_gpu(&mut encoder, "vfx");
        self.play_sound(&camera, logged_before, stage_ms, now_ms);
        self.stage.flush_log(now_ms);
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            self.perf.mark_gpu(&mut encoder, "motion blur");
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        let css = (
            self.canvas.client_width() as f32,
            self.canvas.client_height() as f32,
        );
        self.update_effects(&camera, css, stage_ms);
        let hold = self.grid_hold();
        if let Some(event) = self.glow.set_hold(hold, now_ms) {
            self.record_glow(event);
        }
        self.overlay
            .set_glow(&self.gpu.queue, self.glow.uniform(now_ms));
        self.overlay
            .draw_marks(&mut encoder, marked, &self.gpu.depth);
        self.perf.mark_gpu(&mut encoder, "marks");
        // Auto focus centres the tilt-shift's band on the camera's framed point.
        let centre = if self.tilt.auto_focus {
            camera
                .project(self.camera.target(), css.0, css.1)
                .map_or(self.tilt.centre, |point| {
                    (point[1] / css.1.max(1.0)).clamp(0.0, 1.0)
                })
        } else {
            self.tilt.centre
        };
        let grade = self.cinema.grade(&self.grade);
        let finish = Finish {
            tilt: &self.tilt,
            centre,
            grade: &grade,
            raw: blurring && self.shutter.show_velocity,
        };
        self.post
            .draw(&self.gpu.queue, &mut encoder, &color, source, &finish);
        self.perf.end_gpu(&mut encoder, "post");
        let tray = TrayTarget {
            view: &color,
            size: [width, height],
            css: [css.0, css.1],
        };
        self.dice.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &tray,
            now_ms,
        );
        let dice_cues = self.dice.take_cues();
        if let Some(audio) = &mut self.audio {
            audio.dice(&dice_cues, now_ms);
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        self.perf.gpu_submitted(&self.gpu.queue);
        self.gpu.queue.present(texture);
        let cpu_ms = match (started_ms, self.window.performance()) {
            (Some(started), Some(clock)) => clock.now() - started,
            _ => 0.0,
        };
        self.perf
            .presented(now_ms, due, cpu_ms, self.pacer.lock(), self.pacer.skips());
        self.hud.place_labels(&camera, css.0, css.1, &anchors);
        self.cinema.place(&camera, css, stage_ms);
        self.count_frame(now_ms);
        Ok(())
    }

    /// Plays the sounds of the effect parts this frame started (the stage's log past
    /// `logged_before`) and the sounds now due, each placed in stereo where `camera` shows it.
    fn play_sound(
        &mut self,
        camera: &CameraFrame,
        logged_before: usize,
        stage_ms: f64,
        now_ms: f64,
    ) {
        let Some(audio) = &mut self.audio else {
            return;
        };
        let parts = self.stage.logged().get(logged_before..).unwrap_or_default();
        let width = self.canvas.client_width() as f32;
        let height = self.canvas.client_height() as f32;
        let figures = &self.figures_drawn;
        let pan_of = |anchor: &Anchor| {
            let point = match anchor {
                Anchor::Pan(pan) => return Some(*pan),
                Anchor::Point(point) => *point,
                Anchor::Combatant(id) => figures.get(id)?.0,
            };
            let seen = camera.project(point, width, height)?;
            Some((seen[0] / width.max(1.0) * 2.0 - 1.0).clamp(-1.0, 1.0))
        };
        audio.frame(stage_ms, now_ms, parts, &pan_of);
    }

    /// Points the inspect mode at the square under the pointer seen through `camera` on a page
    /// `css` wide and high, and gives the overlay the effects shown at `now_ms`.
    fn update_effects(&mut self, camera: &CameraFrame, css: (f32, f32), now_ms: f64) {
        let Some(battle) = &self.battle else {
            return;
        };
        if self.inspecting {
            let square = self.pointer.and_then(|pointer| {
                square_under(&battle.grid, pointer, camera.eye, |point| {
                    camera.project(point, css.0, css.1)
                })
            });
            if self.effects.set_inspected(square) {
                match square {
                    Some(square) => self.ask_inspect(square),
                    None => self.hud.set_inspect(Some(INSPECT_HINT)),
                }
            }
        }
        if self.effects.any() || self.effects_drawn {
            let Some(battle) = &self.battle else {
                return;
            };
            let triangles = self.effects.build(&battle.grid, now_ms);
            self.overlay.set_effects(&self.gpu.device, &triangles);
            self.effects_drawn = !triangles.is_empty();
        }
    }

    /// Asks the host about `square` seen from the active combatant, and shows the answer while
    /// the square is still the one inspected.
    fn ask_inspect(&self, square: [u16; 2]) {
        let app = self.this.clone();
        let address = inspect_address(&self.level.id, square[0], square[1]);
        spawn_local(async move {
            let read: Result<InspectView, _> = fetch::json(&address).await;
            let Some(app) = app.upgrade() else {
                return;
            };
            let app = app.borrow();
            if !app.inspecting || app.effects.inspected() != Some(square) {
                return;
            }
            let text = match read {
                Ok(seen) => inspect_text(&seen, app.battle.as_ref()),
                Err(error) => format!("Cannot inspect the square: {error}"),
            };
            app.hud.set_inspect(Some(&text));
        });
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
        if event.ctrl_key() || event.meta_key() || event.repeat() {
            return;
        }
        let code = event.code();
        if event.alt_key() {
            match code.as_str() {
                "Digit1" | "Numpad1" => self.set_lock(FrameLock::Fps24),
                "Digit3" | "Numpad3" => self.set_lock(FrameLock::Fps30),
                "Digit0" | "Numpad0" => self.set_lock(FrameLock::Unlocked),
                _ => return,
            }
            event.prevent_default();
            return;
        }
        let now_ms = self.now_ms();
        let digit = code
            .strip_prefix("Digit")
            .or_else(|| code.strip_prefix("Numpad"))
            .and_then(|digit| digit.parse::<usize>().ok())
            .filter(|digit| (1..=9).contains(digit));
        if let Some(digit) = digit {
            let id = self
                .battle
                .as_ref()
                .and_then(|battle| battle.initiative.get(digit - 1).cloned());
            if let Some(id) = id {
                self.director.hold(Focus::Combatant(id), now_ms);
            }
            return;
        }
        if matches!(code.as_str(), "Space" | "Escape") && self.intro.is_playing() {
            self.intro
                .skip(now_ms, &mut self.director, &self.ladder, &mut self.dice);
            event.prevent_default();
            return;
        }
        match code.as_str() {
            "KeyT" => {
                self.tilt.enabled = !self.tilt.enabled;
                if let Some(controls) = &self.tilt_controls {
                    controls.enabled.set(self.tilt.enabled);
                }
                remember(&self.window, &tilt_query(&self.tilt));
            }
            "KeyK" => {
                if let Some(controls) = &self.grade_controls {
                    toggle_open(&controls.section);
                }
            }
            "KeyM" => {
                if let Some(controls) = &self.shutter_controls {
                    toggle_open(&controls.section);
                }
            }
            "KeyV" => {
                let mut settings = self.director.settings();
                settings.enabled = !settings.enabled;
                self.director.set_settings(settings);
                if let Some(controls) = &self.camera_controls {
                    controls.show(settings);
                }
            }
            "Home" => {
                self.director.hold(Focus::Battle, now_ms);
                event.prevent_default();
            }
            "Tab" => {
                if let Some(id) = self.next_combatant() {
                    self.director.hold(Focus::Combatant(id), now_ms);
                }
                event.prevent_default();
            }
            "KeyC" if self.cutaway.is_some() => {
                self.cutaway_on = !self.cutaway_on;
                self.hud.set_cutaway(self.cutaway_on);
            }
            "KeyF" => self.perf.toggle(),
            "KeyI" => {
                self.inspecting = !self.inspecting;
                if !self.inspecting {
                    self.effects.set_inspected(None);
                }
                self.hud
                    .set_inspect(self.inspecting.then_some(INSPECT_HINT));
            }
            "KeyG" => {
                let shown = !self.overlay.marks_shown();
                self.overlay.show_marks(shown);
            }
            "KeyP" => self.dev_action(path::PAUSE),
            "KeyN" => self.dev_action(path::STEP),
            "KeyR" => self.dev_action(path::RESET),
            _ => {}
        }
    }

    fn press(&mut self, event: &PointerEvent) {
        let drag = match event.button() {
            0 => Drag::Orbit,
            1 | 2 => Drag::Pan,
            _ => return,
        };
        // Capture keeps the drag when the pointer leaves the canvas; without it the drag still
        // works.
        let _ = self.canvas.set_pointer_capture(event.pointer_id());
        self.drag = Some((
            drag,
            event.client_x() as f32,
            event.client_y() as f32,
            false,
        ));
    }

    fn pointer_moved(&mut self, event: &PointerEvent) {
        self.pointer = Some([event.offset_x() as f32, event.offset_y() as f32]);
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
        // A Shift-drag only turns the camera; the follow keeps its framing.
        if !(drag == Drag::Orbit && event.shift_key()) {
            self.director.manual(self.now_ms());
        }
        self.drag = Some((drag, to_x, to_y, true));
    }
}

/// The inspect mode's line for `seen`, naming its combatant from `battle`.
fn inspect_text(seen: &InspectView, battle: Option<&BattleView>) -> String {
    let place = format!("Square ({}, {})", seen.col, seen.row);
    let Some(height_m) = seen.height_m.filter(|_| seen.open) else {
        return format!("{place}: no floor");
    };
    let from = seen.from.as_ref().map(|id| {
        battle
            .and_then(|battle| {
                battle
                    .combatants
                    .iter()
                    .find(|combatant| &combatant.id == id)
            })
            .map_or(id.as_str(), |combatant| combatant.name.as_str())
    });
    let cover = match seen.cover {
        Some(CoverView::None) | None => "no cover",
        Some(CoverView::Half) => "half cover",
        Some(CoverView::ThreeQuarters) => "three-quarters cover",
        Some(CoverView::Total) => "total cover",
    };
    match (from, seen.distance_ft) {
        (Some(from), Some(distance_ft)) => {
            format!("{place}: floor {height_m:.2} m - from {from}: {cover}, {distance_ft} ft")
        }
        _ => format!("{place}: floor {height_m:.2} m"),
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
    on(app, window, "keydown", false, |app, event| {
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
            let (distance_m, now_ms) = (app.camera.distance_m(), app.now_ms());
            app.director.zoomed(distance_m, now_ms);
        }
    })?;
    on(app, canvas, "contextmenu", false, |_, event| {
        event.prevent_default()
    })
}

/// Keeps `lock` in the page address (`?fps=`), so a reload keeps it; the level stays as it is.
fn remember_lock(window: &Window, lock: FrameLock) {
    remember(window, &[(LOCK_PARAMETER, lock.key().to_owned())]);
}

/// Sets `pairs` in the page address, so a reload or a shared link keeps them; the rest of the
/// address stays as it is.
fn remember(window: &Window, pairs: &[(&str, String)]) {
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
fn toggle_open(section: &web_sys::Element) {
    // A refused attribute change leaves the section as it was.
    let _ = section.toggle_attribute("open");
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
