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
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AddEventListenerOptions, Document, EventTarget, HtmlCanvasElement, HtmlElement, KeyboardEvent,
    PointerEvent, UrlSearchParams, WheelEvent, Window,
};

use countersplat_render::camera::Mat4;
use df_protocol::battle::WatchBattleRequest;
use df_protocol::battle::battle_service_client::BattleServiceClient;
use df_rpc_bridge::BrowserConnection;

use crate::animator::{
    ATTACK_EVENT, DAMAGE_EVENT, Pace, Role, SPELL_EVENT, TURN_RADIANS_PER_S, feed_acts, turn_toward,
};
use crate::audio_cues::Anchor;
use crate::audio_mixer::BattleAudio;
use crate::bases::FigureBase;
use crate::camera::{CameraFrame, FIELD_OF_VIEW, OrbitCamera};
use crate::cinema::{Cinema, Landed};
use crate::controls::{Button, Choice, ControlPanel, Slider, Toggle};
use crate::dice_moment::{decided_by, delivering_attack, last_reveal, outcome_at, told_by};
use crate::dice_stage::{DiceStage, TrayTarget};
use crate::dice_surround::{TRAY_LEFT_SHARE, TRAY_TOP_SHARE, TRAY_WIDTH_SHARE};
use crate::director::{Director, Focus};
use crate::effects::{EYE_SHARE, Effects, eye_point};
use crate::feel::{FeelEvent, FeelSettings};
use crate::figures::{Figure, Pose, add_figure, height_m, label_over_top};
use crate::focus::{self, Band, FigureBox, MAX_FIGURES};
use crate::follow::{self, Spring, Subject, framing};
use crate::gallery::{self, GALLERY_PARAMETER, Gallery};
use crate::grid_glow::{GlowEvent, GridGlow, Hold};
use crate::hud::{Hud, element, show_message};
use crate::intro_page::IntroPlayer;
use crate::look::{
    feel_from_query, grade_from_query, grade_query, shutter_from_query, shutter_query,
    tilt_from_query, tilt_query,
};
use crate::model_stage::{ModelInput, ModelStage};
use crate::models::{AnimProfile, AnimState};
use crate::motion::{
    LUNGE_MS, Lunge, STEP_MS, Walk, around_occupied, attacks_before_moving, heading_between,
    moves_after, nearest_foe, space_centre,
};
use crate::motion_blur::{Exposure, MotionBlur};
use crate::overlay::Overlay;
use crate::pacing::{Due, FrameLock, Pacer};
use crate::patina::{self, Parallax, PatinaFrame};
use crate::pause::{FADE_MS, PauseChange, PauseClock, PauseSummary, summary as pause_summary};
use crate::pause_page::PausePage;
use crate::perf::PerfPanel;
use crate::pick::square_under;
use crate::post::{Finish, PatinaControls, PostPass, SCENE_FORMAT, Source};
use crate::shutter::{self, ShutterSettings};
use crate::splat::{Cutaway, SplatLevel, depth_target};
use crate::turn_order::glyph_log;
use crate::turn_order_page::TurnOrderPanel;
use crate::vfx_play::{BLOW_AT_MS, Place};
use crate::vfx_stage::{DrawTargets, FigureState, LogClock, VfxStage, load_library};
use crate::view_cut::{self, ViewCut, ViewCutFollow};
use crate::wire::{
    BattleView, CombatantView, CoverView, CreatureSize, CutawaySettings, DevReply, FeedLine,
    FollowSettings, GradeSettings, GridView, InspectView, LevelEntry, LevelList, NarrationView,
    PatinaSettings, Side, TiltShiftSettings, Tonemap, VfxLogEntry, VfxPhase, dev_address,
    inspect_address, path, state_address,
};
use crate::{fetch, grade};

/// What the inspect mode shows before it points at a square.
const INSPECT_HINT: &str = "Inspect: point at a square";
/// The canvas's element id in `index.html`.
const CANVAS_ID: &str = "battlefield";
const NO_WEBGPU: &str = "This battlefield needs WebGPU. Open it in a recent Chrome or Edge on a \
desktop computer, with hardware acceleration on.";
/// Pixels of drag before a press counts as a drag, so a click does not nudge the camera.
const DRAG_START_PX: f32 = 2.0;
/// The eye stays at least this far above the highest floor, in metres.
const EYE_CLEARANCE_M: f32 = 0.5;
/// The camera's nearest distance, and its farthest past the battle's span, in metres.
const NEAREST_M: f32 = 2.0;
const FARTHEST_SPANS: f32 = 2.5;
const FARTHEST_EXTRA_M: f32 = 20.0;
/// The page address flag (`?dev=1`) that opens with the tool panels on the screen, and the body
/// class that shows them.
const DEV_PARAMETER: &str = "dev";
const DEV_PANELS_CLASS: &str = "dev-panels";
/// The tilt-shift's band eases to the figures over about this long, in seconds, and is logged
/// again once its goal moves by this share of the screen height.
const FOCUS_GLIDE_S: f32 = 0.5;
const FOCUS_LOG_MOVE: f32 = 0.06;
/// A walker is framed toward where it will be this long ahead, in milliseconds.
const WALK_LEAD_MS: f64 = 600.0;
/// A camera subject is measured on the screen this long after its glide, in milliseconds.
const CAMERA_SETTLE_MS: f64 = 200.0;
/// A figure in the camera's way (`follow::in_the_way`) fades to this share, over this long in
/// milliseconds, and back as it clears; its name plate dims under `PLATE_FADED_UNDER`.
const IN_THE_WAY_FADE: f32 = 0.25;
const IN_THE_WAY_GLIDE_MS: f64 = 300.0;
const PLATE_FADED_UNDER: f32 = 0.6;
/// The gallery's feed lines are numbered from here, clear of the battle's own.
const GALLERY_FIRST_SEQ: u64 = 1 << 40;
/// The dice tray's corner, with its gauge and number on its left and its heading over it (left,
/// top, right, bottom, in shares of the screen): the follow keeps its figures out of it.
const TRAY_CORNER: [f32; 4] = [
    TRAY_LEFT_SHARE - 0.07,
    TRAY_TOP_SHARE - 0.07,
    TRAY_LEFT_SHARE + TRAY_WIDTH_SHARE + 0.02,
    1.0,
];
/// A two-shot frames each figure's chest, this share of its height under its eyes.
const TWO_SHOT_CHEST_DROP: f32 = 0.25;
/// A two-shot's spell or missile lands about this long after it leaves, in milliseconds.
const TWO_SHOT_FLIGHT_MS: f64 = 600.0;
/// How long an attacker or a caster keeps facing its target from when it acts, in milliseconds
/// (about the longest swing, shot or cast); then it turns back to the nearest foe.
const ACT_FACE_MS: f64 = 1800.0;
/// A walker passing a square someone stands on steps this share of a square to its side.
const AROUND_SHARE: f32 = 0.45;
/// The DM's line shows this long after the last of its rolls lands, in milliseconds.
const NARRATION_AFTER_DICE_MS: f64 = 400.0;
/// WebSocket upgrade path carrying `BattleService` gRPC-over-WebSocket streams.
const GRPC_PATH: &str = "/battle/grpc";
/// Maximum gRPC message size for `BattleView` JSON snapshots (4 MiB).
const BATTLE_RPC_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Base delay before reconnecting the gRPC stream after a drop, in milliseconds.
const RECONNECT_BASE_MS: u32 = 500;
/// Maximum delay for full-jitter exponential reconnect backoff, in milliseconds.
const RECONNECT_MAX_MS: u32 = 15_000;
/// Polling granularity while waiting on reconnect backoff so `online`/`visibilitychange` wakes
/// cancel the sleep promptly, in milliseconds.
const RECONNECT_WAKE_POLL_MS: u32 = 250;
/// The page address's frame-rate lock parameter.
const LOCK_PARAMETER: &str = "fps";
/// The page address's opening parameter: `0` turns the battle's opening off.
const INTRO_PARAMETER: &str = "intro";

/// Starts the page once the module is loaded.
#[wasm_bindgen(start)]
pub fn start() {
    crate::wake_lock::enable();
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
    /// The cut through the scan between the camera and what it films (`view_cut`), and when it
    /// was last eased, on the stage's clock.
    view_cut: ViewCutFollow,
    view_cut_ms: f64,
    camera: OrbitCamera,
    director: Director,
    /// The stage's clock at the last frame, which the camera and its director run on: input
    /// holds the camera on it, so a pause or a slowed beat does not stretch the hold.
    camera_ms: f64,
    /// Whether the tool panels are on the screen (`set_dev_panels`).
    dev_panels: bool,
    /// What the camera films now, for its `feel:camera` log lines.
    camera_shot: Option<CameraShot>,
    /// How much of each figure in the camera's way shows now (1 whole), by combatant id, and
    /// when it was last eased.
    in_the_way: BTreeMap<String, f32>,
    in_the_way_ms: f64,
    /// The effect gallery while it is open (`?gallery=1`, or E with the tool panels shown), its
    /// caption, and the number of its next feed line.
    gallery: Option<(Gallery, HtmlElement)>,
    gallery_seq: u64,
    /// Whether the gallery paused the battle on the host (it resumes it as it closes); until the
    /// host says it runs again, its pause does not stop the page's play clock.
    gallery_held: bool,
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
    /// Whether the tilt-shift focuses on the figures (`focus`), its band as it eases, and the
    /// band last logged as `feel:focus`.
    tilt_figures: bool,
    focus_band: Option<FocusEase>,
    focus_logged: Option<(String, Band)>,
    grade: GradeSettings,
    grade_controls: Option<GradeControls>,
    shutter: ShutterSettings,
    shutter_controls: Option<ShutterControls>,
    /// The picture's patina (`patina`), its tool panel section and the motes' camera slide.
    patina: PatinaSettings,
    patina_controls: Option<PatinaControls>,
    parallax: Parallax,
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
    /// The pose each figure keeps until the rolls deciding its change land, and until when, by
    /// id.
    held_poses: BTreeMap<String, (Pose, f64)>,
    /// The DM's newest line taken, the one waiting for its dice, and the caption showing (its
    /// number, from when and until when).
    narration_taken: u64,
    narration_due: Option<NarrationDue>,
    caption_shown: Option<(u64, f64, f64)>,
    /// What the panels (the turn order, the plates, the feed) show of each combatant while the
    /// rolls deciding its change are still to land, the reveals they wait for, and when they
    /// were last brought up to date (`dice_moment::told_by`).
    told: Vec<CombatantView>,
    told_reveals: Vec<(u64, f64)>,
    told_at_ms: f64,
    /// The play clock, which stands still while the battle is paused, the pause screen and what
    /// it tells (`pause`, `pause_page`).
    pause: PauseClock,
    pause_page: Option<PausePage>,
    pause_told: Option<PauseSummary>,
    /// Whether the figures must be built again on the next frame.
    figures_stale: bool,
    /// The lines of fire, areas and inspected square shown, and whether the overlay holds any.
    effects: Effects,
    effects_drawn: bool,
    /// The spell effects, missiles and figure pictures (`vfx_stage`).
    stage: VfxStage,
    /// The rigged figures (`model_stage`).
    models: ModelStage,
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
    /// Shared flag waking `finisher_play`'s poller when a lethal hit or battle end arrives.
    finisher_wake: Rc<Cell<bool>>,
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
    let asked = |key: &str| {
        query
            .as_ref()
            .and_then(|query| query.get(key))
            .is_some_and(|value| value == "1")
    };
    let gallery_asked = asked(GALLERY_PARAMETER);
    let dev_panels = asked(DEV_PARAMETER) || gallery_asked;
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
    let (width, height, _) = canvas_size(&window, &canvas);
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
    // The roof cutaway is a development option, off unless the scene turns it on.
    let cutaway_settings: CutawaySettings = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref())
        .and_then(|scene| scene.cutaway)
        .unwrap_or_default();
    let cutaway = battle.as_ref().ok().map(|battle| {
        Cutaway::over_grid(
            &battle.grid,
            cutaway_settings.clip_height_m,
            cutaway_settings.margin_m,
        )
    });
    let follow: FollowSettings = battle
        .as_ref()
        .ok()
        .and_then(|battle| battle.scene.as_ref())
        .and_then(|scene| scene.follow)
        .unwrap_or_default();
    hud.set_cutaway(cutaway.is_some() && cutaway_settings.on);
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
    let director = Director::new(follow);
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
    let patina = scene.and_then(|scene| scene.patina).unwrap_or_default();
    let patina_controls = PatinaControls::new(&mut controls, &patina);
    let cinema = Cinema::new(
        document,
        &mut controls,
        feel_from_query(FeelSettings::default(), address),
    );
    let audio = BattleAudio::new(document, &mut controls, &level.id);
    let post = PostPass::new(&gpu.device, gpu.view_format);
    let motion_blur = MotionBlur::new(&gpu.device);
    let mut stage = VfxStage::new(&gpu.device, &level.id);
    stage.set_footsteps(
        scene
            .and_then(|scene| scene.footsteps)
            .unwrap_or_default()
            .strength,
    );
    if let Ok(battle) = &battle {
        stage.set_floor(&battle.grid);
    }
    let mut models = ModelStage::new(&gpu.device);
    models.add_controls(&mut controls);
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
    // Without its screen a pause still stops the battle; only the overlay is missing.
    let mut pause_page = PausePage::new(document);
    match load_library().await {
        Ok(library) => {
            if let Some(page) = &mut pause_page {
                page.set_art(library.manifest.sprites.clone());
            }
            intro.set_art(library.manifest.sprites.clone());
            ladder.set_art(library.manifest.sprites.clone());
            stage.set_library(&gpu.device, &gpu.queue, library);
        }
        Err(error) => hud.set_problem(&format!("No effects or figure art: {error}")),
    }
    let finisher_wake = Rc::new(Cell::new(false));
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
        cutaway_on: cutaway_settings.on,
        view_cut: ViewCutFollow::default(),
        view_cut_ms: 0.0,
        camera,
        director,
        camera_ms: 0.0,
        dev_panels,
        camera_shot: None,
        in_the_way: BTreeMap::new(),
        in_the_way_ms: 0.0,
        gallery: None,
        gallery_seq: GALLERY_FIRST_SEQ,
        gallery_held: false,
        controls,
        camera_controls,
        post,
        motion_blur,
        tilt,
        tilt_controls,
        tilt_figures: true,
        focus_band: None,
        focus_logged: None,
        grade,
        grade_controls,
        shutter,
        shutter_controls,
        patina,
        patina_controls,
        parallax: Parallax::default(),
        previous_view: None,
        figures_drawn: BTreeMap::new(),
        turn_started_seq: 0,
        battle: None,
        movers: BTreeMap::new(),
        acted_seq: 0,
        held_poses: BTreeMap::new(),
        narration_taken: 0,
        narration_due: None,
        caption_shown: None,
        told: Vec::new(),
        told_reveals: Vec::new(),
        told_at_ms: 0.0,
        pause: PauseClock::default(),
        pause_page,
        pause_told: None,
        figures_stale: false,
        effects: Effects::default(),
        effects_drawn: false,
        stage,
        models,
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
        finisher_wake: Rc::clone(&finisher_wake),
    }));
    {
        let mut state = app.borrow_mut();
        state.this = Rc::downgrade(&app);
        let now_ms = state.now_ms();
        state.set_dev_panels(dev_panels, now_ms);
        state.set_gallery(gallery_asked, now_ms);
        let patina = state.patina;
        state.set_patina(patina, now_ms);
        if let Ok(battle) = battle {
            let now_ms = window.performance().map_or(0.0, |clock| clock.now());
            state.show_battle(battle, now_ms);
        }
    }
    listen(&app, &canvas, &window)?;
    let level_id = app.borrow().level.id.clone();
    if dev_panels {
        let (moved_app, moved_window) = (Rc::downgrade(&app), window.clone());
        let refresh: Rc<dyn Fn()> = Rc::new(move || {
            let (app, window) = (moved_app.clone(), moved_window.clone());
            spawn_local(async move { refresh_battle(&app, &window).await });
        });
        crate::timeline::start_bar(document, &window, &level_id, refresh)?;
    }
    crate::finisher_play::start(document, &window, &level_id, finisher_wake)?;
    let reconnect_wake = install_reconnect_listeners(&app, &window, document);
    spawn_local(watch_battle(
        Rc::downgrade(&app),
        window.clone(),
        reconnect_wake,
    ));
    start_frames(app, &window)
}

/// How a combatant's figure moves: its walk, its newest lunge and the way it faces.
#[derive(Debug, Clone, PartialEq)]
/// The tilt-shift's band as it eases toward the figures (`App::focus_tilt`).
struct FocusEase {
    centre: Spring,
    half: Spring,
    last_ms: f64,
}

/// What the camera films, for its `feel:camera` log lines.
struct CameraShot {
    /// `<subject>/actor:<id>[/target:<id>]`.
    key: String,
    subject: Subject,
    since_ms: f64,
    /// When its glide has settled and what the camera shows is measured.
    settled_ms: f64,
    measured: bool,
}

/// A `feel:camera` line for the effect log, on the stage's clock.
fn camera_entry(part: String, start: bool, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: "feel:camera".to_owned(),
        part,
        phase: if start {
            VfxPhase::Start
        } else {
            VfxPhase::End
        },
        at_ms,
        duration_ms,
        hit: None,
        play_ms: None,
    }
}

struct Mover {
    walk: Walk,
    lunge: Option<Lunge>,
    /// Radians about the vertical; 0 faces +Z.
    heading: f32,
    /// A modelled figure's walk pace (`model_stage`); `None` for a sprite's.
    pace: Option<Pace>,
    /// The heading it holds while it acts (toward its target), and from when until when.
    face: Option<Face>,
    /// The foe it faces between its actions, once one is picked (`motion::nearest_foe`).
    foe: Option<String>,
    /// When it last turned, for its turning pace.
    turned_ms: Option<f64>,
}

/// A heading an acting figure holds toward its target.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Face {
    heading: f32,
    from_ms: f64,
    until_ms: f64,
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

    /// Turns the figure at `now_ms`: toward its lunge, along its walk, toward the target it acts
    /// on, else (when it `stands`) smoothly toward `foe_heading`, its nearest foe.
    fn turn(&mut self, now_ms: f64, foe_heading: Option<f32>, stands: bool) {
        let elapsed_s = (now_ms - self.turned_ms.unwrap_or(now_ms)).max(0.0) as f32 / 1000.0;
        self.turned_ms = Some(now_ms);
        if let Some(lunge) = self.lunge.filter(|lunge| lunge.active(now_ms)) {
            self.heading = lunge.heading;
        } else if self.walk.moving(now_ms)
            && let Some(heading) = self.walk.heading(now_ms)
        {
            self.heading = heading;
        } else if let Some(face) = self
            .face
            .filter(|face| (face.from_ms..face.until_ms).contains(&now_ms))
        {
            self.heading = face.heading;
        } else if let Some(wanted) = foe_heading.filter(|_| stands) {
            self.heading = turn_toward(self.heading, wanted, TURN_RADIANS_PER_S * elapsed_s);
        }
    }
}

/// How much a whole pause greys (share of saturation taken), darkens (in stops) and blurs (in
/// screen pixels) the battle under its screen.
const PAUSE_GREY: f32 = 0.75;
const PAUSE_DARKEN_EV: f32 = 1.1;
const PAUSE_BLUR_PX: f32 = 5.0;

/// `grade` greyed and darkened by `paused` (0 to 1) of a pause.
fn paused_grade(grade: &GradeSettings, paused: f32) -> GradeSettings {
    GradeSettings {
        saturation: grade.saturation * (1.0 - PAUSE_GREY * paused),
        vibrance: grade.vibrance * (1.0 - PAUSE_GREY * paused),
        exposure_ev: grade.exposure_ev - PAUSE_DARKEN_EV * paused,
        ..*grade
    }
}

/// `tilt` softened over the whole screen by `paused` (0 to 1) of a pause.
fn paused_tilt(tilt: &TiltShiftSettings, paused: f32) -> TiltShiftSettings {
    if paused <= 0.0 {
        return *tilt;
    }
    let band = if tilt.enabled { tilt.height } else { 0.0 };
    TiltShiftSettings {
        enabled: true,
        height: band * (1.0 - paused),
        feather: if tilt.enabled { tilt.feather } else { 0.0001 },
        blur_px: (if tilt.enabled { tilt.blur_px } else { 0.0 }).max(PAUSE_BLUR_PX * paused),
        ..*tilt
    }
}

/// Whether `point` (on the floor) lies in `combatant`'s space on `grid`.
fn covers(grid: &GridView, combatant: &CombatantView, point: [f32; 3]) -> bool {
    let reach = f32::from(combatant.size.squares()) * grid.square_m * 0.5;
    let centre = space_centre(grid, combatant.col, combatant.row, combatant.size);
    (point[0] - centre[0]).abs() < reach && (point[2] - centre[2]).abs() < reach
}

/// The DM's line read at `read_ms`, to show at `show_ms` (stage times), once its dice landed.
struct NarrationDue {
    line: NarrationView,
    show_ms: f64,
    read_ms: f64,
}

/// The pose `combatant`'s figure shows at `now_ms`: the one `held` keeps until its rolls land,
/// else its own.
fn pose_shown(
    held: &BTreeMap<String, (Pose, f64)>,
    combatant: &CombatantView,
    now_ms: f64,
) -> Pose {
    match held.get(&combatant.id) {
        Some(&(pose, until_ms)) if now_ms < until_ms => pose,
        _ => pose_of(combatant),
    }
}

/// When a modelled figure's effect of action `state` leaves its body after the action starts,
/// in milliseconds: a spell or missile at its release, a blow just before it lands (it lands
/// `BLOW_AT_MS` after); `None` for a sprite.
fn leaves_ms(
    models: &ModelStage,
    target: (Option<&str>, Option<&str>),
    profile: &AnimProfile,
    state: AnimState,
    variant: u64,
) -> Option<f64> {
    let release_ms = models
        .release_ms_for(target.0, target.1, profile, state, variant)
        .filter(|release_ms| *release_ms > 0.0)?;
    Some(match state {
        AnimState::Cast | AnimState::Ranged | AnimState::Thrown => release_ms,
        _ => (release_ms - BLOW_AT_MS).max(0.0),
    })
}

/// Resolves `(built_in_art_for_model, custom_model_url, anim_profile)` for `combatant`.
/// A combatant carrying custom Look Studio visuals (`model_url`, `standee_url`, or `portrait_url`)
/// never falls back to a mismatched demo 3D character; it uses its own `model_url` when ready or
/// its custom cutout standee otherwise.
fn combatant_model_target<'a>(
    stage: &'a VfxStage,
    combatant: &'a CombatantView,
) -> (Option<&'a str>, Option<&'a str>, AnimProfile) {
    let model_url = combatant
        .visual
        .as_ref()
        .and_then(|visual| visual.model_url.as_deref());
    let has_custom_2d = combatant
        .visual
        .as_ref()
        .is_some_and(|visual| visual.standee_url.is_some() || visual.portrait_url.is_some());
    let model_art = if model_url.is_some() || has_custom_2d {
        None
    } else {
        stage.art_id(&combatant.id, &combatant.kind, combatant.size)
    };
    let profile = AnimProfile::from_combatant(&combatant.kind, combatant.visual.as_ref());
    (model_art, model_url, profile)
}

/// A `feel:caption` log line of the DM's line `number`: its caption shows or goes.
fn caption_entry(number: u64, phase: VfxPhase, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: "feel:caption".to_owned(),
        part: format!("line:{number}"),
        phase,
        at_ms,
        duration_ms,
        hit: None,
        play_ms: None,
    }
}

/// Whether two figures stand on the same spot: one is the other.
fn same_spot(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).hypot(a[2] - b[2]) < 0.05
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
    /// On, the band spans the figures and every figure stays sharp (`focus`); off, the fixed
    /// screen band of the settings above.
    figures: Toggle,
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
            figures: panel.toggle(&section, "Focus on the figures", true)?,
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

fn grpc_url(window: &Window) -> Option<String> {
    let location = window.location();
    let protocol = location.protocol().ok()?;
    let host = location.host().ok()?;
    let scheme = if protocol == "https:" { "wss" } else { "ws" };
    let path = fetch::scoped(GRPC_PATH);
    Some(format!("{scheme}://{host}{path}"))
}

/// Full-jitter exponential backoff in `[0, min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * 2^attempt)]`.
fn jittered_backoff_ms(attempt: u32) -> u32 {
    let shift = attempt.min(6);
    let ceiling = RECONNECT_BASE_MS
        .saturating_mul(1_u32 << shift)
        .min(RECONNECT_MAX_MS);
    let sample = (js_sys::Math::random() * f64::from(ceiling)).round() as u32;
    sample.clamp(RECONNECT_WAKE_POLL_MS, RECONNECT_MAX_MS)
}

/// Sleeps up to `duration_ms`, waking early if `wake` is signalled by `online` or
/// `visibilitychange`.
async fn sleep_until_woken(window: &Window, duration_ms: u32, wake: &Rc<Cell<bool>>) {
    let mut remaining = duration_ms;
    while remaining > 0 {
        if wake.replace(false) {
            return;
        }
        let step = remaining.min(RECONNECT_WAKE_POLL_MS);
        sleep_ms(window, step).await;
        remaining = remaining.saturating_sub(step);
    }
}

/// Attaches browser `online` and `visibilitychange` listeners (owned on `App::listeners`) so
/// transient network drops or screen wakes reconnect the battle stream immediately.
fn install_reconnect_listeners(
    app: &Rc<RefCell<App>>,
    window: &Window,
    document: &Document,
) -> Rc<Cell<bool>> {
    let wake = Rc::new(Cell::new(false));
    let mut state = app.borrow_mut();

    let wake_online = Rc::clone(&wake);
    let on_online = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
        wake_online.set(true);
    });
    // Event listener registration on a live window/document only fails on torn-down pages.
    let _ = window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
    state.listeners.push(on_online);

    let wake_vis = Rc::clone(&wake);
    let doc_vis = document.clone();
    let on_visibility = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
        if !doc_vis.hidden() {
            wake_vis.set(true);
        }
    });
    let _ = document.add_event_listener_with_callback(
        "visibilitychange",
        on_visibility.as_ref().unchecked_ref(),
    );
    state.listeners.push(on_visibility);

    wake
}

/// Streams `BattleView` snapshots from `BattleService.WatchBattle` over WebSocket for as long as
/// the page lives, falling back to a one-shot HTTP refresh and reconnecting with full-jitter
/// exponential backoff (`500ms -> 15s`) plus immediate `online`/`visibilitychange` wake.
async fn watch_battle(app: Weak<RefCell<App>>, window: Window, wake: Rc<Cell<bool>>) {
    let mut attempt: u32 = 0;
    loop {
        wake.set(false);
        let Some(level) = app.upgrade().map(|app| app.borrow().level.id.clone()) else {
            return;
        };
        if let Some(url) = grpc_url(&window)
            && let Ok((_connection, channel)) = BrowserConnection::connect(&url).await
        {
            let mut client = BattleServiceClient::new(channel)
                .max_decoding_message_size(BATTLE_RPC_MESSAGE_BYTES)
                .max_encoding_message_size(BATTLE_RPC_MESSAGE_BYTES);
            if let Ok(response) = client.watch_battle(WatchBattleRequest { level }).await {
                let mut stream = response.into_inner();
                while let Ok(Some(event)) = stream.message().await {
                    attempt = 0;
                    let Some(strong) = app.upgrade() else {
                        return;
                    };
                    if let Ok(battle) =
                        serde_json::from_slice::<BattleView>(&event.battle_view_json)
                    {
                        let now_ms = window.performance().map_or(0.0, |clock| clock.now());
                        strong.borrow_mut().show_battle(battle, now_ms);
                    }
                }
            }
        }
        if app.upgrade().is_none() {
            return;
        }
        // Graceful HTTP fallback when the WebSocket stream is unavailable or drops.
        refresh_battle(&app, &window).await;
        let delay_ms = jittered_backoff_ms(attempt);
        attempt = attempt.saturating_add(1);
        sleep_until_woken(&window, delay_ms, &wake).await;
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

/// The canvas's size in device pixels and CSS pixels, read from the DOM once per frame.
fn canvas_size(window: &Window, canvas: &HtmlCanvasElement) -> (u32, u32, (f32, f32)) {
    let ratio = window.device_pixel_ratio();
    let css_width = canvas.client_width();
    let css_height = canvas.client_height();
    // Client sizes are small non-negative CSS pixel counts.
    let size = |css: i32| ((f64::from(css.max(1)) * ratio).round() as u32).max(1);
    (
        size(css_width),
        size(css_height),
        (css_width as f32, css_height as f32),
    )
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
    fn show_battle(&mut self, mut battle: BattleView, page_ms: f64) {
        // Everything the battle shows runs on the play clock, which stands still while paused;
        // the gallery holds the battle on the host but plays on.
        if self.gallery_held && self.gallery.is_none() && !battle.paused {
            self.gallery_held = false;
        }
        // A gallery opened with the page (`?gallery=1`) holds the battle at its first read.
        if self.gallery.is_some() && self.battle.is_none() && !battle.paused {
            self.gallery_held = true;
            self.hold_battle(true);
        }
        let paused = battle.paused && !self.gallery_held && self.gallery.is_none();
        if let Some(change) = self.pause.set(paused, page_ms) {
            if let Some(audio) = &mut self.audio {
                audio.set_paused(paused);
            }
            self.log_pause(change);
        }
        let now_ms = self.pause.play_ms(page_ms);
        self.stage.set_play_clock(page_ms, now_ms);
        // The state leaves the grid's drape out; the level list carries it.
        battle.grid.drape_cm.clone_from(&self.level.drape_cm);
        let grid_changed = self.battle.as_ref().map(|shown| &shown.grid) != Some(&battle.grid);
        if grid_changed {
            self.overlay.set_grid(&self.gpu.device, &battle.grid);
            self.stage.set_floor(&battle.grid);
            let event = self.glow.reveal(&battle.grid, now_ms);
            self.record_glow(event, LogClock::Play);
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
        // A new turn takes the camera back from a manual move or a held focus.
        if active_changed && !self.intro.is_playing() {
            self.director.turn_started(self.camera_ms);
        }
        let heard_seq = if newest_seq < self.acted_seq {
            0
        } else {
            self.acted_seq
        };
        self.acted_seq = newest_seq;
        // The dice moments are queued first: nothing a roll decides shows before its die lands
        // (the blow, the hurt, a fall, a death and the turns after it, the numbers, the DM's line).
        // The opening announces the first turn itself; later turns sweep in.
        let quiet = self.intro.is_playing() || battle.opening.is_some();
        if heard_seq == 0 {
            self.told.clone_from(&battle.combatants);
        }
        // Until the new rolls are queued, nothing they decide is told.
        let mut unqueued = self.dice.reveals(now_ms);
        unqueued.extend(
            battle
                .dice_rolls
                .iter()
                .filter(|roll| roll.seq > heard_seq)
                .map(|roll| (roll.seq, f64::INFINITY)),
        );
        self.ladder
            .show(&told_by(&battle, &self.told, &unqueued, now_ms), quiet);
        let play_ms = self.pause.play_ms(now_ms);
        self.intro.offer(
            &battle,
            play_ms,
            &mut self.director,
            &self.ladder,
            &mut self.dice,
        );
        self.dice.offer(&battle, now_ms);
        // Every roll still to land, earlier reads' among them: an outcome in this read may wait
        // for a roll queued before it.
        let reveals = self.dice.reveals(now_ms);
        if heard_seq == 0 {
            // The page's first read, a restarted battle or a replay moved: nothing waits.
            self.held_poses.clear();
            self.narration_due = None;
            self.narration_taken = 0;
        }
        // A figure that falls, dies or stands up in the read keeps the pose shown until the last
        // of its rolls lands.
        if let (Some(shown), Some(until_ms)) = (&self.battle, last_reveal(&reveals)) {
            for combatant in &battle.combatants {
                let Some(before) = shown
                    .combatants
                    .iter()
                    .find(|before| before.id == combatant.id)
                else {
                    continue;
                };
                let was = pose_shown(&self.held_poses, before, now_ms);
                if was != pose_of(combatant) {
                    self.held_poses
                        .insert(combatant.id.clone(), (was, until_ms));
                }
            }
        }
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
        let battle_ended = battle.phase == "ended" || battle.winner.is_some();
        let any_down = battle
            .combatants
            .iter()
            .any(|combatant| combatant.hit_points <= 0);
        if battle_ended || any_down {
            self.finisher_wake.set(true);
        }
        let mut movers = BTreeMap::new();
        // Each new walk's path, to light its squares on the grid as it starts.
        let mut paths: Vec<(Vec<[f32; 2]>, f64)> = Vec::new();
        for combatant in &battle.combatants {
            let to = place(combatant);
            let (model_art, model_url, profile) = combatant_model_target(&self.stage, combatant);
            if let Some(url) = model_url {
                self.models
                    .want_custom_model(url, profile.species_id.as_deref(), combatant.size);
            } else if let Some(art) = model_art {
                self.models.want(art);
            }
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
                    // It passes beside anyone standing on its path, never through them.
                    let occupied: Vec<bool> = points
                        .iter()
                        .map(|point| {
                            battle.combatants.iter().any(|other| {
                                other.id != combatant.id && covers(grid, other, *point)
                            })
                        })
                        .collect();
                    let start = mover.at(now_ms);
                    around_occupied(start, &mut points, &occupied, grid.square_m * AROUND_SHARE);
                    // An attack made before the move is acted out first: the walk waits for its
                    // lunge.
                    let walk_ms = if attacks_before_moving(&fresh, &combatant.id, ATTACK_EVENT) {
                        now_ms + LUNGE_MS
                    } else {
                        now_ms
                    };
                    // A modelled figure walks at its clip's pace, so its feet keep to the ground.
                    let pace = self.models.pace_for(
                        model_art,
                        model_url,
                        &profile,
                        points.len(),
                        battle.grid.square_m,
                    );
                    let step_ms = pace.map_or(STEP_MS, |pace| pace.step_ms);
                    if let Some(audio) = self.audio.as_mut().filter(|_| walked > 0) {
                        audio.walk(&combatant.id, walk_ms, walked, step_ms);
                    }
                    if walked > 0 {
                        let path = points.iter().map(|point| [point[0], point[2]]).collect();
                        paths.push((path, walk_ms));
                    }
                    let walk = Walk::along(start, &points, walk_ms);
                    Mover {
                        walk: if pace.is_some() {
                            walk.paced(step_ms)
                        } else {
                            walk
                        },
                        lunge: None,
                        heading: mover.heading,
                        pace,
                        face: None,
                        foe: mover.foe,
                        turned_ms: mover.turned_ms,
                    }
                }
                None => {
                    let foes = match combatant.side {
                        Side::Heroes => Side::Enemies,
                        Side::Enemies => Side::Heroes,
                    };
                    // It first faces its nearest foe, or the middle of the foes when none stands.
                    let facing = nearest_foe(combatant, &battle.combatants)
                        .map_or_else(|| middle_of(foes), place);
                    Mover {
                        walk: Walk::still(to),
                        lunge: None,
                        heading: heading_between(to, facing).unwrap_or(0.0),
                        pace: None,
                        face: None,
                        foe: None,
                        turned_ms: None,
                    }
                }
            };
            movers.insert(combatant.id.clone(), mover);
        }
        // The grid's glow runs on the page clock; a walk starts on the play clock.
        for (path, walk_ms) in &paths {
            let event = self
                .glow
                .highlight(path, grid.square_m, page_ms + (walk_ms - now_ms));
            self.record_glow(event, LogClock::Page);
        }
        let combatants: BTreeMap<&str, &CombatantView> = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.as_str(), combatant))
            .collect();
        let model_targets: BTreeMap<&str, (Option<String>, Option<String>, AnimProfile)> =
            combatants
                .iter()
                .map(|(&id, combatant)| {
                    let (art, url, profile) = combatant_model_target(&self.stage, combatant);
                    (
                        id,
                        (
                            art.map(ToOwned::to_owned),
                            url.map(ToOwned::to_owned),
                            profile,
                        ),
                    )
                })
                .collect();
        let target_of = |id: &str| {
            model_targets
                .get(id)
                .map(|(art, url, profile)| ((art.as_deref(), url.as_deref()), profile))
        };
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
            // It reaches its target as the attack roll lands: a modelled one's blow, a sprite's
            // lunge at its farthest.
            let lead_ms = feed_acts(line)
                .iter()
                .find(|act| act.role == Role::Actor)
                .and_then(|act| {
                    let (target, profile) = target_of(attacker)?;
                    leaves_ms(&self.models, target, profile, act.state, line.seq)
                })
                .unwrap_or(LUNGE_MS / 2.0);
            let started_ms = outcome_at(&reveals, line.seq)
                .map_or(started_ms, |landed_ms| started_ms.max(landed_ms - lead_ms));
            if let (Some(mover), Some(heading)) =
                (movers.get_mut(attacker), heading_between(from, aim))
            {
                mover.lunge = Some(Lunge {
                    heading,
                    started_ms,
                });
                // It keeps facing its target for its whole swing or shot.
                mover.face = Some(Face {
                    heading,
                    from_ms: started_ms,
                    until_ms: started_ms + ACT_FACE_MS,
                });
            }
        }
        // Each line of fire and area since the last read, from where its creatures stood then: a
        // creature that moves later in the read is still where its walk starts, and the mark shows
        // at once; otherwise it shows once its actor has walked.
        // The first read only places the figures: its events happened before the page opened.
        let marked = if self.battle.is_some() {
            &fresh[..]
        } else {
            &[]
        };
        // A caster turns to its target as it casts.
        let mut faces = Vec::new();
        // When each modelled caster's spell leaves its hands: its effects in the read wait for it.
        let mut released: BTreeMap<String, f64> = BTreeMap::new();
        for (index, line) in marked.iter().enumerate() {
            let walked = |id: &str| {
                let mover = movers.get(id)?;
                let size = combatants.get(id)?.size;
                Some(if moves_after(marked, index, id) {
                    (eye_point(mover.walk.at(now_ms), size), size, now_ms)
                } else {
                    let walked_ms = mover.walk.finished_ms().max(now_ms);
                    (eye_point(mover.walk.destination(), size), size, walked_ms)
                })
            };
            // The actor starts acting once it has walked; a modelled one's spell or missile shows
            // at its release, its blow as the strike lands.
            let acts = feed_acts(line);
            let acting = acts.iter().find(|act| act.role == Role::Actor);
            // What the line shows waits for the roll that decides it: a modelled actor's effect
            // leaves its body as the die lands, a sprite's starts then; a hurt waits for the roll
            // that hit (the one before its damage roll).
            let landed_ms = if line.kind == DAMAGE_EVENT {
                outcome_at(&reveals, line.seq.saturating_sub(1))
                    .or_else(|| outcome_at(&reveals, line.seq))
            } else if line.kind == SPELL_EVENT {
                // A spell's attack or save roll follows it, before the next action: its release
                // lands as that die does.
                let next_action = marked[index + 1..]
                    .iter()
                    .find(|later| {
                        later.kind == SPELL_EVENT
                            || !later.path.is_empty()
                            || (later.kind == ATTACK_EVENT && later.actor != line.actor)
                    })
                    .map(|later| later.seq);
                decided_by(&reveals, line.seq, next_action)
                    .or_else(|| outcome_at(&reveals, line.seq))
            } else {
                // A feature an attack delivers (a Sneak Attack) waits for that attack's die,
                // whichever side of it the feed tells it.
                let decider = delivering_attack(marked, index)
                    .map_or(line.seq, |attack| marked[attack].seq.max(line.seq));
                outcome_at(&reveals, decider)
            };
            let leaves = acting.and_then(|act| {
                let (target, profile) = target_of(&act.id)?;
                leaves_ms(&self.models, target, profile, act.state, line.seq)
            });
            let acts_ms = line.actor.as_deref().and_then(walked).map(|(_, _, ms)| {
                landed_ms.map_or(ms, |landed_ms| ms.max(landed_ms - leaves.unwrap_or(0.0)))
            });
            if let (Some(act), Some(acts_ms), Some(leaves)) = (acting, acts_ms, leaves) {
                released.insert(act.id.clone(), acts_ms + leaves);
            }
            let not_before_ms = landed_ms.unwrap_or(f64::MIN);
            let stood = |id: &str| {
                let (eye, size, ready_ms) = walked(id)?;
                let released_ms = released.get(id).copied().unwrap_or(ready_ms);
                Some((eye, size, ready_ms.max(released_ms).max(not_before_ms)))
            };
            let actor = line.actor.as_deref().and_then(stood);
            // The line of fire and the area's tinted squares are the rules' view (cover, the
            // squares hit): a developer's marks, drawn only with the tool panels. The TV shows the
            // attack's own effect.
            for shot in line.shots.iter().filter(|_| self.dev_panels) {
                if let (Some((from, _, started_ms)), Some((to, size, _))) =
                    (actor, stood(&shot.target))
                {
                    self.effects
                        .add_shot(from, to, height_m(size), shot.cover, started_ms);
                }
            }
            if let Some(area) = &line.area {
                let started_ms = actor.map_or(now_ms, |(_, _, started_ms)| started_ms);
                if self.dev_panels {
                    self.effects.add_area(area.clone(), started_ms);
                }
                let squares: Vec<[f32; 2]> = area
                    .squares
                    .iter()
                    .map(|&[col, row]| {
                        let centre = grid.square_centre_m(col, row);
                        [centre[0], centre[2]]
                    })
                    .collect();
                let event =
                    self.glow
                        .highlight(&squares, grid.square_m, page_ms + (started_ms - now_ms));
                self.record_glow(event, LogClock::Page);
            }
            // Where a modelled actor's effect leaves its body, facing what it aims at.
            let aim = line
                .target
                .as_deref()
                .or_else(|| line.shots.first().map(|shot| shot.target.as_str()));
            if let (Some(actor_id), Some(cue)) = (line.actor.as_deref(), line.cue.as_ref()) {
                self.models.note_cue(actor_id, cue, aim);
            }
            // A spell's attack leaves the caster's hands, which cast it in its own line.
            let by_spell = line.kind == ATTACK_EVENT
                && line.cue.as_ref().is_some_and(|cue| cue.spell.is_some());
            let gesture = acting.map(|act| (act.id.as_str(), act.state)).or_else(|| {
                line.actor
                    .as_deref()
                    .filter(|_| by_spell)
                    .map(|id| (id, AnimState::Cast))
            });
            let hand = match (gesture, actor, aim.and_then(stood)) {
                (Some((id, state)), Some((from, size, _)), Some((to, _, _))) => self
                    .models
                    .weapon_anchors(id)
                    .map(|anchors| anchors.tip_world_pos)
                    .or_else(|| {
                        let base = [from[0], from[1] - height_m(size) * EYE_SHARE, from[2]];
                        let heading = heading_between(from, to).unwrap_or(0.0);
                        target_of(id).and_then(|(target, profile)| {
                            self.models.release_point_for(
                                target,
                                profile,
                                (state, line.seq),
                                base,
                                heading,
                            )
                        })
                    }),
                _ => None,
            };
            let models = &self.models;
            let place_of = |id: &str| {
                let (eye, size, ready_ms) = stood(id)?;
                let height_m = height_m(size);
                let base = [eye[0], eye[1] - height_m * EYE_SHARE, eye[2]];
                Some((
                    Place {
                        base,
                        eye,
                        height_m,
                        hand: hand.filter(|_| line.actor.as_deref() == Some(id)),
                        chest: models.anchors(id).map(|anchors| anchors.chest),
                    },
                    ready_ms,
                ))
            };
            let delivery = delivering_attack(marked, index)
                .and_then(|attack| Some(marked[attack].cue.as_ref()?.kind));
            self.stage.stage(line, grid, &place_of, delivery, now_ms);
            // Each modelled figure's part in the line: the actor once it has walked, a target as
            // the blow lands (a hurt waits for its hit flash).
            let ready_ms = actor
                .map_or(now_ms, |(_, _, ready_ms)| ready_ms)
                .max(not_before_ms);
            for act in &acts {
                let Some((target, profile)) = target_of(&act.id) else {
                    continue;
                };
                let at_ms = match act.role {
                    Role::Actor => acts_ms.unwrap_or(now_ms.max(not_before_ms)),
                    Role::Target => ready_ms + BLOW_AT_MS,
                };
                self.models
                    .act_for(&act.id, target, profile, (act.state, line.seq), at_ms);
            }
            // A blow or spell by or against a modelled figure is filmed as a low two-shot, held
            // through the blow; a critical one slows as it lands.
            let modelled = |id: &str| {
                target_of(id)
                    .is_some_and(|(target, _)| self.models.is_ready_for(target.0, target.1))
            };
            if matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT)
                && let (Some(actor_id), Some(aimed)) = (line.actor.as_deref(), aim)
                && (modelled(actor_id) || modelled(aimed))
                && let (Some((from, from_size, _)), Some((to, to_size, _))) = (actor, stood(aimed))
            {
                let chest = |eye: [f32; 3], size| {
                    [
                        eye[0],
                        eye[1] - height_m(size) * TWO_SHOT_CHEST_DROP,
                        eye[2],
                    ]
                };
                let lands_ms = if line.shots.is_empty() && line.kind == ATTACK_EVENT {
                    BLOW_AT_MS
                } else {
                    TWO_SHOT_FLIGHT_MS
                };
                let critical = line.shots.iter().any(|shot| shot.critical);
                // Following, the camera already films the pair (`camera_subject`).
                let framed = self.director.focus() == &Focus::Follow;
                self.cinema.two_shot(
                    (chest(from, from_size), chest(to, to_size)),
                    (acts_ms.unwrap_or(now_ms), ready_ms + lands_ms),
                    critical,
                    framed,
                );
            }
            if line.kind == SPELL_EVENT
                && let (Some(caster), Some((from, _, _)), Some((to, _, _))) =
                    (line.actor.as_deref(), actor, aim.and_then(stood))
                && let Some(heading) = heading_between(from, to)
            {
                faces.push((caster.to_owned(), heading, acts_ms.unwrap_or(now_ms)));
            }
        }
        for (caster, heading, from_ms) in faces {
            if let Some(mover) = movers.get_mut(&caster) {
                mover.face = Some(Face {
                    heading,
                    from_ms,
                    until_ms: from_ms + ACT_FACE_MS,
                });
            }
        }
        self.movers = movers;
        if active_changed && let Some(square) = self.effects.inspected() {
            self.ask_inspect(square);
        }
        // The sound reads the landings before the camera's feel takes them.
        if let Some(audio) = &mut self.audio {
            let heard: &[&FeedLine] = if self.battle.is_some() { &fresh } else { &[] };
            audio.read(heard, &battle, self.stage.landings(), &reveals, now_ms);
        }
        let landed = Landed {
            first_ms: reveals
                .iter()
                .map(|(_, at_ms)| *at_ms)
                .reduce(f64::min)
                .unwrap_or(f64::MIN),
            last_ms: last_reveal(&reveals).unwrap_or(f64::MIN),
        };
        self.cinema.observe(
            self.battle.as_ref(),
            &battle,
            &fresh,
            &mut self.stage,
            now_ms,
            landed,
        );
        // The DM's line waits for every roll queued, its own moment's among them.
        let all_landed_ms = last_reveal(&self.dice.reveals(now_ms));
        self.hold_narration(battle.narration.as_ref(), all_landed_ms, now_ms);
        self.battle = Some(battle);
        self.told_reveals = reveals;
        self.tell(now_ms);
        self.figures_stale = true;
    }

    /// Brings the panels (the turn order, the plates, the feed) up to what the landed rolls tell
    /// at `now_ms` (`dice_moment::told_by`); once the last has landed they show the battle as read.
    fn tell(&mut self, now_ms: f64) {
        let Some(battle) = &self.battle else {
            return;
        };
        let told = told_by(battle, &self.told, &self.told_reveals, now_ms);
        // A row's status glyphs changing is logged as `feel:status_glyphs`.
        let glyphs = self.ladder.show(&told, true);
        self.stage
            .record(glyph_log(&glyphs, now_ms), LogClock::Page);
        self.hud.set_battle(&told);
        self.pause_told = Some(pause_summary(&told, &self.level.name));
        self.told_at_ms = now_ms;
        if last_reveal(&self.told_reveals).is_none_or(|last_ms| last_ms <= now_ms) {
            self.told.clone_from(&battle.combatants);
            self.told_reveals.clear();
        }
    }

    /// Shows the pause screen as much as it shows at page time `now_ms`, and logs its show and
    /// hide.
    fn show_pause(&mut self, now_ms: f64) {
        if let Some(change) = self.pause.overlay_change(now_ms) {
            self.log_pause(change);
        }
        if let (Some(page), Some(told)) = (&mut self.pause_page, &self.pause_told) {
            page.show(told, self.pause.shown(now_ms));
        }
    }

    /// Logs a pause change as `feel:pause`: the battle's pause (part `pause`) and the screen's
    /// show and hide (part `overlay`), each end with how long it lasted.
    fn log_pause(&mut self, change: PauseChange) {
        let (part, phase, at_ms, duration_ms) = match change {
            PauseChange::Paused { at_ms } => ("pause", VfxPhase::Start, at_ms, 0.0),
            PauseChange::Resumed { at_ms, paused_ms } => ("pause", VfxPhase::End, at_ms, paused_ms),
            PauseChange::Shown { at_ms } => ("overlay", VfxPhase::Start, at_ms, FADE_MS),
            PauseChange::Hidden { at_ms, shown_ms } => ("overlay", VfxPhase::End, at_ms, shown_ms),
        };
        self.stage.record(
            vec![VfxLogEntry {
                seq: 0,
                recipe: "feel:pause".to_owned(),
                part: part.to_owned(),
                phase,
                at_ms,
                duration_ms,
                hit: None,
                play_ms: None,
            }],
            LogClock::Page,
        );
    }

    /// Tells the panels more as each waiting roll lands.
    fn tell_landed(&mut self, now_ms: f64) {
        let landed = self
            .told_reveals
            .iter()
            .any(|&(_, at_ms)| at_ms > self.told_at_ms && at_ms <= now_ms);
        if landed {
            self.tell(now_ms);
        }
    }

    /// Takes the DM's line `line` read at `now_ms`, to show once `landed_ms` (the last roll
    /// queued) has landed and a beat passed: its outcome is never told before its die shows it.
    fn hold_narration(
        &mut self,
        line: Option<&NarrationView>,
        landed_ms: Option<f64>,
        now_ms: f64,
    ) {
        let Some(line) = line.filter(|line| line.number != self.narration_taken) else {
            return;
        };
        self.narration_taken = line.number;
        let show_ms = landed_ms.map_or(now_ms, |landed_ms| {
            now_ms.max(landed_ms + NARRATION_AFTER_DICE_MS)
        });
        self.narration_due = Some(NarrationDue {
            line: line.clone(),
            show_ms,
            read_ms: now_ms,
        });
    }

    /// Shows the DM's waiting line once its time comes, caption and clip together, the caption
    /// for the whole clip and a beat from then; logs `feel:caption` as it shows and as it goes.
    fn show_narration(&mut self, now_ms: f64) {
        if let Some((number, shown_ms, until_ms)) = self.caption_shown
            && now_ms >= until_ms
        {
            let entry = caption_entry(number, VfxPhase::End, now_ms, now_ms - shown_ms);
            self.stage.record(vec![entry], LogClock::Play);
            self.caption_shown = None;
        }
        let Some(due) = self.narration_due.take_if(|due| now_ms >= due.show_ms) else {
            return;
        };
        let mut line = due.line;
        // A line held for its dice starts its caption and clip now; one shown at once has aged
        // since the host voiced it.
        line.age_ms = if due.show_ms > due.read_ms {
            (now_ms - due.show_ms).max(0.0) as u64
        } else {
            line.age_ms + (now_ms - due.read_ms).max(0.0) as u64
        };
        let left_ms = f64::from(line.caption_ms) - line.age_ms as f64;
        if left_ms <= 0.0 {
            return;
        }
        self.hud.set_narration(Some(&line));
        if let Some(audio) = &mut self.audio {
            audio.narrate(&line, now_ms);
        }
        let entry = caption_entry(line.number, VfxPhase::Start, now_ms, left_ms);
        self.stage.record(vec![entry], LogClock::Play);
        self.caption_shown = Some((line.number, now_ms, now_ms + left_ms));
    }

    /// Builds the figures at their places at `now_ms` when they move, and returns each
    /// combatant's label point above its head.
    fn place_figures(&mut self, now_ms: f64) -> BTreeMap<String, [f32; 3]> {
        let animating = self.movers.values().any(|mover| mover.animating(now_ms));
        let mut anchors = BTreeMap::new();
        let Some(battle) = &self.battle else {
            return anchors;
        };
        // Between actions each standing figure turns to its nearest living foe, following it as
        // it walks; a new foe faced is logged.
        let mut faced = Vec::new();
        // While a fall or a death waits for its roll, nobody turns away from the one falling.
        let holding = self
            .held_poses
            .values()
            .any(|&(_, until_ms)| now_ms < until_ms);
        for combatant in &battle.combatants {
            let kept = self
                .movers
                .get(&combatant.id)
                .and_then(|mover| mover.foe.as_deref())
                .filter(|_| holding)
                .and_then(|id| battle.combatants.iter().find(|other| other.id == id));
            let foe = kept.or_else(|| nearest_foe(combatant, &battle.combatants));
            let foe_at = foe
                .and_then(|foe| self.movers.get(&foe.id))
                .map(|foe| foe.at(now_ms));
            let Some(mover) = self.movers.get_mut(&combatant.id) else {
                continue;
            };
            let foe_heading = foe_at.and_then(|at| heading_between(mover.at(now_ms), at));
            let stands = pose_shown(&self.held_poses, combatant, now_ms) == Pose::Standing;
            mover.turn(now_ms, foe_heading, stands);
            if stands
                && let Some(foe) = foe
                && mover.foe.as_deref() != Some(foe.id.as_str())
            {
                faced.push(VfxLogEntry {
                    seq: 0,
                    recipe: format!("anim:{}:face", combatant.id),
                    part: format!("foe:{}", foe.id),
                    phase: VfxPhase::Start,
                    at_ms: now_ms,
                    duration_ms: 0.0,
                    hit: None,
                    play_ms: None,
                });
                mover.foe = Some(foe.id.clone());
            }
        }
        if !faced.is_empty() {
            self.stage.record(faced, LogClock::Stage);
        }
        let mut triangles = Vec::new();
        let mut previous: Vec<[f32; 3]> = Vec::new();
        self.stage
            .ensure_standees(&self.gpu.queue, &battle.combatants);
        let mut before = Vec::new();
        let mut moved = false;
        let mut pictured = Vec::with_capacity(battle.combatants.len());
        let mut bases = Vec::with_capacity(battle.combatants.len());
        for combatant in &battle.combatants {
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            let base = mover.at(now_ms);
            let pose = pose_shown(&self.held_poses, combatant, now_ms);
            let standee_url = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.standee_url.as_deref());
            let has_custom_visual = combatant.visual.as_ref().is_some_and(|visual| {
                visual.standee_url.is_some() || visual.portrait_url.is_some()
            });
            let (model_art, model_url, _) = combatant_model_target(&self.stage, combatant);
            let is_modelled = self.models.is_ready_for(model_art, model_url);
            bases.push(FigureBase {
                id: &combatant.id,
                centre: base,
                size: combatant.size,
                side: combatant.side,
                acting: battle.active.as_ref() == Some(&combatant.id),
                pose,
                shown: self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0),
            });
            anchors.insert(
                combatant.id.clone(),
                label_over_top(base, combatant.size, pose),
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
                modelled: is_modelled,
                standee_url,
                has_custom_visual,
            });
            if self.figures_stale || animating {
                let figure = Figure {
                    base,
                    heading: mover.heading,
                    size: combatant.size,
                    side: combatant.side,
                    pose,
                    body: !self.stage.has_art_for(
                        &combatant.id,
                        &combatant.kind,
                        combatant.size,
                        standee_url,
                        has_custom_visual,
                    ),
                };
                let first = triangles.len();
                add_figure(&mut triangles, &figure);
                // The same figure where it stood on the last frame, for its motion.
                let now = (base, mover.heading);
                let then = if let Some(slot) = self.figures_drawn.get_mut(&combatant.id) {
                    Some(std::mem::replace(slot, now))
                } else {
                    self.figures_drawn.insert(combatant.id.clone(), now);
                    None
                };
                moved |= then.is_some_and(|then| then != now);
                let (base, heading) = then.unwrap_or(now);
                before.clear();
                add_figure(
                    &mut before,
                    &Figure {
                        base,
                        heading,
                        ..figure
                    },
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
                .set_figures(&self.gpu.device, &self.gpu.queue, &triangles, &previous);
        }
        self.overlay.set_bases(
            &self.gpu.device,
            &self.gpu.queue,
            &bases,
            battle.grid.square_m,
            now_ms,
        );
        self.stage.set_figures(&pictured, now_ms);
        let mut modelled = Vec::with_capacity(battle.combatants.len());
        for combatant in &battle.combatants {
            let (model_art, model_url, profile) = combatant_model_target(&self.stage, combatant);
            if !self.models.is_ready_for(model_art, model_url) {
                continue;
            }
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            let Some(mut look) = self.stage.model_look(&combatant.id) else {
                continue;
            };
            look.fade *= self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
            let aim_target = self
                .models
                .aim_target_id(&combatant.id)
                .and_then(|target_id| self.models.anchors(target_id))
                .map(|target_anchors| target_anchors.chest);
            modelled.push(ModelInput {
                id: &combatant.id,
                art: model_art,
                model_url,
                profile,
                base: mover.at(now_ms),
                heading: mover.heading,
                pose: pose_shown(&self.held_poses, combatant, now_ms),
                moving: mover.pace.filter(|_| mover.walk.moving(now_ms)),
                look,
                loadout: combatant
                    .visual
                    .as_ref()
                    .and_then(|visual| visual.loadout.as_ref()),
                aim_target,
            });
        }
        self.models
            .update(&self.gpu.device, &self.gpu.queue, &modelled, now_ms);
        self.stage
            .set_weapon_vfx(self.models.weapon_trails(), self.models.bowstrings());
        let log = self.models.take_log();
        if !log.is_empty() {
            self.stage.record(log, LogClock::Stage);
        }
        // A modelled figure's label stands over its own posed head, so it never reads as its
        // neighbour's.
        for (id, anchor) in &mut anchors {
            if let Some(plate) = self.models.plate(id) {
                *anchor = plate;
            }
        }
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
    fn record_glow(&mut self, event: GlowEvent, clock: LogClock) {
        self.stage.record_feel(
            vec![FeelEvent {
                kick: event.recipe,
                part: "grid",
                start: true,
                at_ms: event.at_ms,
                duration_ms: event.duration_ms,
                trauma: 0.0,
            }],
            clock,
        );
    }

    /// Moves the camera toward its director's goal for `now_ms`, on a view `aspect` wide, and
    /// keeps its eye above the floor and the cut.
    fn drive_camera(&mut self, now_ms: f64, aspect: f32, css: (f32, f32)) {
        let now = self.camera.pose();
        let subject = self.camera_subject(now_ms);
        let goal = self.camera_goal(
            subject.as_ref().map(|(_, subject)| subject),
            now_ms,
            aspect,
            css,
        );
        if let Some(pose) = self.director.step(goal, now, now_ms) {
            self.camera.set_pose(pose);
        }
        // Each hand-over between the follow and a held focus, with its reason.
        let changes: Vec<VfxLogEntry> = self
            .director
            .take_changes()
            .into_iter()
            .map(|change| {
                let what = if change.focus == Focus::Follow {
                    "resumed"
                } else {
                    "suspended"
                };
                let part = format!(
                    "follow/{what}/focus:{}/reason:{}",
                    change.focus.key(),
                    change.reason
                );
                camera_entry(part, true, change.at_ms, 0.0)
            })
            .collect();
        if !changes.is_empty() {
            self.stage.record(changes, LogClock::Stage);
        }
        self.note_camera_subject(subject, goal, now_ms, aspect, css);
        self.camera.set_lowest_eye(self.lowest_eye_m());
        self.fade_in_the_way(now_ms, aspect);
    }

    /// Eases each figure in the camera's way to `IN_THE_WAY_FADE` and every other back to whole,
    /// for the shot filmed at `now_ms` on a view `aspect` wide; the figures are drawn again while
    /// any fade moves. Only a followed shot fades anyone.
    fn fade_in_the_way(&mut self, now_ms: f64, aspect: f32) {
        let step = ((now_ms - self.in_the_way_ms) / IN_THE_WAY_GLIDE_MS).clamp(0.0, 1.0) as f32
            * (1.0 - IN_THE_WAY_FADE);
        self.in_the_way_ms = now_ms;
        let pose = self.camera.pose();
        let filmed = self
            .camera_shot
            .as_ref()
            .map(|shot| shot.subject.figures())
            .unwrap_or_default();
        let Some(battle) = self.battle.as_ref() else {
            return;
        };
        let mut moving = false;
        for combatant in &battle.combatants {
            let Some(figure) = self.camera_figure(combatant, now_ms) else {
                continue;
            };
            let own = filmed
                .iter()
                .any(|shown| same_spot(shown.feet, figure.feet));
            let goal =
                if !own && follow::in_the_way(&figure, &filmed, &pose, (FIELD_OF_VIEW, aspect)) {
                    IN_THE_WAY_FADE
                } else {
                    1.0
                };
            let shown = self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
            let next = shown + (goal - shown).clamp(-step, step);
            if (next - shown).abs() > f32::EPSILON {
                moving = true;
            }
            if next >= 1.0 {
                self.in_the_way.remove(&combatant.id);
            } else {
                self.in_the_way.insert(combatant.id.clone(), next);
            }
        }
        self.figures_stale |= moving;
        let dimmed: BTreeSet<&str> = self
            .in_the_way
            .iter()
            .filter(|(_, shown)| **shown < PLATE_FADED_UNDER)
            .map(|(id, _)| id.as_str())
            .collect();
        self.hud.dim_labels(&dimmed);
    }

    /// How tall `combatant`'s figure is drawn standing, in metres: its model's (its species'
    /// height) once that stands for it, else its picture's or stand-in's (its size's height).
    fn figure_height_m(&self, combatant: &CombatantView) -> f32 {
        let (model_art, model_url, _) = combatant_model_target(&self.stage, combatant);
        self.models
            .height_m_for(model_art, model_url)
            .unwrap_or_else(|| height_m(combatant.size))
    }

    /// `combatant` as the camera sees it at `now_ms`, standing where its walk has it; `None`
    /// when it is not on the table or lies down (a lying figure is in no one's way).
    fn camera_figure(&self, combatant: &CombatantView, now_ms: f64) -> Option<follow::Figure> {
        let mover = self.movers.get(&combatant.id)?;
        (pose_shown(&self.held_poses, combatant, now_ms) == Pose::Standing).then(|| {
            follow::Figure {
                feet: mover.at(now_ms),
                height_m: self.figure_height_m(combatant),
            }
        })
    }

    /// The standing figures `subject` does not film, at `now_ms`: the ones that may stand in its
    /// way.
    fn bystanders(&self, subject: &Subject, now_ms: f64) -> Vec<follow::Figure> {
        let filmed = subject.figures();
        self.battle
            .iter()
            .flat_map(|battle| &battle.combatants)
            .filter_map(|combatant| self.camera_figure(combatant, now_ms))
            .filter(|figure| {
                !filmed
                    .iter()
                    .any(|shown| same_spot(shown.feet, figure.feet))
            })
            .collect()
    }

    /// Eases the view cutaway toward what the camera films at `stage_ms`: every figure once the
    /// battle is over, the follow's (or a held combatant's) subject, or the whole battle area on
    /// Home's view and a free camera. Each new subject is logged as `feel:view_cut`.
    fn follow_view_cut(&mut self, stage_ms: f64) {
        let elapsed_s = ((stage_ms - self.view_cut_ms) / 1000.0) as f32;
        self.view_cut_ms = stage_ms;
        let focus = self.director.current(stage_ms).clone();
        let goal = match focus {
            Focus::Battle | Focus::Free => self.area_view_cut(),
            _ if matches!(self.grid_hold(), Hold::Ended) => self.ended_view_cut(stage_ms),
            _ => self
                .camera_shot
                .as_ref()
                .map(|shot| (shot.key.clone(), ViewCut::filming(&shot.subject))),
        };
        let Some(part) = self.view_cut.step(goal, elapsed_s) else {
            return;
        };
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:view_cut".to_owned(),
            part,
            phase: VfxPhase::Start,
            at_ms: stage_ms,
            duration_ms: f64::from(view_cut::EASE_S) * 1000.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Stage);
    }

    /// The view cutaway over every combatant at `stage_ms`, standing or fallen: the battle's
    /// closing shot.
    fn ended_view_cut(&self, stage_ms: f64) -> Option<(String, ViewCut)> {
        let battle = self.battle.as_ref()?;
        let figures: Vec<follow::Figure> = battle
            .combatants
            .iter()
            .filter_map(|combatant| {
                Some(follow::Figure {
                    feet: self.movers.get(&combatant.id)?.at(stage_ms),
                    height_m: self.figure_height_m(combatant),
                })
            })
            .collect();
        ViewCut::over(&figures).map(|cut| ("ended".to_owned(), cut))
    }

    /// The view cutaway across the whole battle area, as the camera's eye sees it now.
    fn area_view_cut(&self) -> Option<(String, ViewCut)> {
        let grid = &self.battle.as_ref()?.grid;
        let floor_y = grid
            .heights
            .iter()
            .flatten()
            .fold(grid.origin_m[1], |high, floor| high.max(*floor));
        let far = [
            grid.origin_m[0] + f32::from(grid.cols) * grid.square_m,
            grid.origin_m[1],
            grid.origin_m[2] + f32::from(grid.rows) * grid.square_m,
        ];
        let eye = self.camera.pose().eye();
        let cut = ViewCut::across(grid.origin_m, far, floor_y, eye);
        Some(("battle".to_owned(), cut))
    }

    /// The lowest the camera's eye may be: over the highest floor, by the eye's clearance. The
    /// roof cutaway (a development option) does not raise it: the view cut clears the eye's way.
    fn lowest_eye_m(&self) -> f32 {
        self.battle.as_ref().map_or(f32::NEG_INFINITY, |battle| {
            let floors = battle.grid.heights.iter().flatten();
            floors.fold(battle.grid.origin_m[1], |high, floor| high.max(*floor)) + EYE_CLEARANCE_M
        })
    }

    /// The pose the camera should glide to at `now_ms` for `subject` (the follow's or a held
    /// combatant's); the whole battle on Home; `None` leaves it where it is.
    fn camera_goal(
        &mut self,
        subject: Option<&Subject>,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<follow::Pose> {
        let focus = self.director.current(now_ms).clone();
        let now = self.camera.pose();
        match focus {
            Focus::Free => None,
            Focus::Battle => {
                let grid = &self.battle.as_ref()?.grid;
                let corner = |col: u16, row: u16| {
                    [
                        grid.origin_m[0] + f32::from(col) * grid.square_m,
                        grid.origin_m[1],
                        grid.origin_m[2] + f32::from(row) * grid.square_m,
                    ]
                };
                let whole = framing(&[corner(0, 0), corner(grid.cols, grid.rows)], 0.0)?;
                Some(follow::Pose {
                    target: whole.centre,
                    distance_m: self.camera.fit_distance(whole.radius_m, aspect),
                    ..now
                })
            }
            Focus::Combatant(_) | Focus::Follow => Some(follow::compose(
                subject?,
                &self.bystanders(subject?, now_ms),
                now.yaw,
                (FIELD_OF_VIEW, aspect),
                &self.camera_room(css),
            )),
        }
    }

    /// Where the follow films at this moment: the screen clear of the turn order and the panels
    /// shown (`follow::Frame::around`), the dice tray's corner avoided, the grid's scenery and the
    /// lowest the eye may be.
    fn camera_room(&self, css: (f32, f32)) -> follow::Room {
        let (width, height) = (css.0.max(1.0), css.1.max(1.0));
        let mut panels = Vec::new();
        if let Some(document) = self.window.document() {
            for selector in [".ladder", ".hud", ".feed", ".controls", ".perf", ".banner"] {
                let Some(found) = document
                    .query_selector(selector)
                    .ok()
                    .flatten()
                    .and_then(|found| found.dyn_into::<HtmlElement>().ok())
                else {
                    continue;
                };
                if found.has_attribute("data-off") || found.class_list().contains("hidden") {
                    continue;
                }
                // A fixed panel's offsets are the page's; a hidden one has no size.
                let (left, top) = (found.offset_left() as f32, found.offset_top() as f32);
                let (wide, high) = (found.offset_width() as f32, found.offset_height() as f32);
                if wide < 1.0 || high < 1.0 {
                    continue;
                }
                panels.push(follow::Panel {
                    edges: [
                        left / width,
                        top / height,
                        (left + wide) / width,
                        (top + high) / height,
                    ],
                    rail: selector == ".ladder",
                });
            }
        }
        follow::Room {
            frame: follow::Frame::around(&panels, TRAY_CORNER),
            scenery: self
                .battle
                .as_ref()
                .map(|battle| follow::Scenery::of(&battle.grid))
                .unwrap_or_default(),
            view_cut: self.view_cut.enabled(),
            lowest_eye_m: self.lowest_eye_m(),
        }
    }

    /// Who the camera films at `now_ms` and how: a held combatant standing; following, the active
    /// combatant walking (framed ahead of itself), aiming at its newest target this turn (a
    /// two-shot), casting over an area, or standing. With the id of the acting figure and its
    /// target, for the log.
    fn camera_subject(&mut self, now_ms: f64) -> Option<(String, Subject)> {
        let focus = self.director.current(now_ms).clone();
        let battle = self.battle.as_ref()?;
        let figure = |id: &str| {
            let mover = self.movers.get(id)?;
            let combatant = battle
                .combatants
                .iter()
                .find(|combatant| combatant.id == id)?;
            Some(follow::Figure {
                feet: mover.at(now_ms),
                height_m: self.figure_height_m(combatant),
            })
        };
        if let (Focus::Follow, Some([(actor, from), (target, to)])) =
            (&focus, self.gallery_pair(now_ms))
        {
            return Some((
                format!("gallery/{}/target:{}", actor.id, target.id),
                Subject::TwoShot {
                    actor: from,
                    target: to,
                },
            ));
        }
        // Once the last die has told the battle's end, the follow frames the winners standing.
        let won = self.pause_told.as_ref().and_then(|told| told.winner);
        if let (Focus::Follow, Some(side)) = (&focus, won) {
            let standing: Vec<follow::Figure> = battle
                .combatants
                .iter()
                .filter(|combatant| combatant.side == side && combatant.hit_points > 0)
                .filter_map(|combatant| figure(&combatant.id))
                .collect();
            let points: Vec<[f32; 3]> = standing
                .iter()
                .flat_map(|figure| {
                    let [x, y, z] = figure.feet;
                    [figure.feet, [x, y + figure.height_m, z]]
                })
                .collect();
            if let (Some(first), Some(spread)) = (standing.first(), framing(&points, 0.5)) {
                let subject = Subject::Area {
                    actor: *first,
                    centre: spread.centre,
                    radius_m: spread.radius_m,
                };
                return Some((format!("survivors:{}", side.key()), subject));
            }
        }
        let active = match focus {
            Focus::Combatant(id) => return Some((id.clone(), Subject::Idle(figure(&id)?))),
            Focus::Follow => battle.active.as_deref()?,
            Focus::Battle | Focus::Free => return None,
        };
        let actor = figure(active)?;
        let mover = self.movers.get(active)?;
        if mover.walk.moving(now_ms) {
            let ahead = mover.walk.at(now_ms + WALK_LEAD_MS);
            return Some((
                active.to_owned(),
                Subject::Move {
                    walker: actor,
                    ahead,
                },
            ));
        }
        // Its newest action this turn with a target or an area (an attack, a spell).
        let acted = battle.feed.iter().rev().find(|line| {
            line.seq > self.turn_started_seq
                && line.actor.as_deref() == Some(active)
                && (line.target.is_some() || line.area.is_some())
        });
        if let Some(area) = acted.and_then(|line| line.area.as_ref())
            && !area.squares.is_empty()
        {
            let grid = &battle.grid;
            let squares: Vec<[f32; 3]> = area
                .squares
                .iter()
                .map(|&[col, row]| space_centre(grid, col, row, CreatureSize::Medium))
                .collect();
            if let Some(spread) = framing(&squares, grid.square_m * 0.5) {
                let subject = Subject::Area {
                    actor,
                    centre: spread.centre,
                    radius_m: spread.radius_m,
                };
                return Some((format!("{active}/area"), subject));
            }
        }
        if let Some(target_id) = acted.and_then(|line| line.target.as_deref())
            && target_id != active
            && let Some(target) = figure(target_id)
        {
            return Some((
                format!("{active}/target:{target_id}"),
                Subject::TwoShot { actor, target },
            ));
        }
        Some((active.to_owned(), Subject::Idle(actor)))
    }

    /// Logs a new camera subject as `feel:camera` with the distance and the acting figure's
    /// height on the screen the follow planned, and again once its glide has settled with what the
    /// camera shows (`measure_camera`).
    fn note_camera_subject(
        &mut self,
        subject: Option<(String, Subject)>,
        goal: Option<follow::Pose>,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) {
        let (Some((who, subject)), Some(goal)) = (subject, goal) else {
            // The camera stops filming anyone: say why it stands still.
            if self.camera_shot.take().is_some() {
                let part = format!("none/focus:{}", self.director.focus().key());
                self.stage
                    .record(vec![camera_entry(part, true, now_ms, 0.0)], LogClock::Stage);
            }
            return;
        };
        let key = format!("{}/actor:{who}", subject.key());
        if self
            .camera_shot
            .as_ref()
            .is_some_and(|shot| shot.key == key)
        {
            if let Some(shot) = &mut self.camera_shot {
                shot.subject = subject;
            }
            return;
        }
        let view_px = css.1.max(1.0);
        let share = follow::figure_share(&subject.actor(), &goal, FIELD_OF_VIEW, aspect);
        let glide_ms = f64::from(self.director.settings().glide_s) * 1000.0;
        let part = format!(
            "{key}/planned/distance_m:{:.2}/figure_px:{:.0}/view_px:{view_px:.0}/pitch_deg:{:.0}",
            goal.distance_m,
            share * view_px,
            goal.pitch.to_degrees(),
        );
        self.stage.record(
            vec![camera_entry(part, true, now_ms, glide_ms)],
            LogClock::Stage,
        );
        self.camera_shot = Some(CameraShot {
            key,
            subject,
            settled_ms: now_ms + glide_ms + CAMERA_SETTLE_MS,
            since_ms: now_ms,
            measured: false,
        });
    }

    /// Once a subject's glide has settled, logs what the filmed `camera` shows of its acting
    /// figure: the eye's distance to it and its height on the screen, in CSS pixels.
    fn measure_camera(&mut self, camera: &CameraFrame, css: (f32, f32), now_ms: f64) {
        let Some(shot) = self.camera_shot.as_mut().filter(|shot| !shot.measured) else {
            return;
        };
        if now_ms < shot.settled_ms {
            return;
        }
        shot.measured = true;
        let actor = shot.subject.actor();
        let head = [actor.feet[0], actor.feet[1] + actor.height_m, actor.feet[2]];
        let figure_px = match (
            camera.project(actor.feet, css.0, css.1),
            camera.project(head, css.0, css.1),
        ) {
            (Some(feet), Some(head)) => (feet[1] - head[1]).abs(),
            _ => 0.0,
        };
        let middle = [
            actor.feet[0],
            actor.feet[1] + actor.height_m * 0.5,
            actor.feet[2],
        ];
        let distance_m = (0..3)
            .map(|axis| (camera.eye[axis] - middle[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        let part = format!(
            "{}/shown/distance_m:{distance_m:.2}/figure_px:{figure_px:.0}/view_px:{:.0}",
            shot.key, css.1
        );
        let since_ms = shot.since_ms;
        self.stage.record(
            vec![camera_entry(part, false, now_ms, now_ms - since_ms)],
            LogClock::Stage,
        );
    }

    /// The tilt-shift for the frame `camera` films at `stage_ms` (`now_ms` on the page's clock):
    /// its settings, its band's centre and the boxes of the figures it keeps sharp. Focused on
    /// the figures, the band eases over every figure in view and the shot sets the strength
    /// (`focus`), logged as `feel:focus`; else the settings' band, on the framed point with auto
    /// focus.
    fn focus_tilt(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        stage_ms: f64,
        now_ms: f64,
    ) -> (TiltShiftSettings, f32, Vec<FigureBox>) {
        let aspect = css.0 / css.1.max(1.0);
        let on_screen = |point: [f32; 3]| {
            camera
                .project(point, css.0, css.1)
                .map(|[x, y]| [x / css.0.max(1.0), y / css.1.max(1.0)])
        };
        let mut figures = Vec::new();
        if let Some(battle) = &self.battle {
            for combatant in &battle.combatants {
                let Some(mover) = self.movers.get(&combatant.id) else {
                    continue;
                };
                let feet = mover.at(stage_ms);
                let tall = self.figure_height_m(combatant);
                // A fallen figure lies along the floor; a standing one rises to its head.
                let (reach, top) = if combatant.hit_points <= 0 {
                    (tall * 0.6, 0.6)
                } else {
                    (tall * 0.35, tall * 1.08)
                };
                let corners: Vec<[f32; 2]> = [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)]
                    .iter()
                    .flat_map(|(x, z)| {
                        [0.0, top]
                            .map(|up| [feet[0] + x * reach, feet[1] + up, feet[2] + z * reach])
                    })
                    .filter_map(on_screen)
                    .collect();
                // The acting figure first, so it is kept when there are more than the most.
                let acting = battle.active.as_deref() == Some(combatant.id.as_str());
                if let Some(found) = FigureBox::around(&corners, aspect) {
                    if acting {
                        figures.insert(0, found);
                    } else {
                        figures.push(found);
                    }
                }
            }
        }
        figures.truncate(MAX_FIGURES);
        if !self.tilt_figures {
            self.focus_band = None;
            let centre = if self.tilt.auto_focus {
                on_screen(self.camera.target()).map_or(self.tilt.centre, |[_, y]| y.clamp(0.0, 1.0))
            } else {
                self.tilt.centre
            };
            return (self.tilt, centre, Vec::new());
        }
        let wide = matches!(self.director.focus(), Focus::Battle);
        let strength = focus::strength(self.camera.pose().pitch, wide);
        let least_half = self.tilt.height.max(0.0) * 0.5;
        let goal = focus::band_of(&figures, least_half).unwrap_or(Band {
            centre: self.tilt.centre,
            half: least_half,
        });
        let ease = self.focus_band.get_or_insert_with(|| FocusEase {
            centre: Spring::at(goal.centre),
            half: Spring::at(goal.half),
            last_ms: now_ms,
        });
        let elapsed_s = (((now_ms - ease.last_ms) / 1000.0) as f32).clamp(0.0, 0.1);
        ease.last_ms = now_ms;
        let band = Band {
            centre: ease.centre.step(goal.centre, FOCUS_GLIDE_S, elapsed_s),
            half: ease.half.step(goal.half, FOCUS_GLIDE_S, elapsed_s),
        };
        let blur_px = self.tilt.blur_px * strength;
        self.log_focus(goal, figures.len(), blur_px, now_ms);
        let focused = TiltShiftSettings {
            height: band.half * 2.0,
            blur_px,
            angle_deg: 0.0,
            ..self.tilt
        };
        (focused, band.centre, figures)
    }

    /// Logs the tilt-shift's focus as `feel:focus` when its subject changes or its band moves:
    /// its far (top) and near (bottom) edges as shares of the screen height, the figures kept
    /// sharp and the blur.
    fn log_focus(&mut self, goal: Band, figures: usize, blur_px: f32, now_ms: f64) {
        if !self.tilt.enabled {
            return;
        }
        let subject = self.camera_shot.as_ref().map_or_else(
            || format!("{:?}", self.director.focus()).to_lowercase(),
            |shot| shot.key.clone(),
        );
        let moved = self.focus_logged.as_ref().is_none_or(|(logged, band)| {
            *logged != subject
                || (band.centre - goal.centre).abs() > FOCUS_LOG_MOVE
                || (band.half - goal.half).abs() > FOCUS_LOG_MOVE
        });
        if !moved {
            return;
        }
        let (far, near) = goal.far_near();
        let part = format!(
            "subject:{subject}/far:{far:.2}/near:{near:.2}/figures:{figures}/blur_px:{blur_px:.1}"
        );
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:focus".to_owned(),
            part,
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: f64::from(FOCUS_GLIDE_S) * 1000.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Page);
        self.focus_logged = Some((subject, goal));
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

    /// Puts the tool panels (level and keys, feed, look settings, performance) on the TV or takes
    /// them off at `now_ms` (the page's clock), and logs it as `feel:dev_panels`. Their keys work
    /// either way.
    fn set_dev_panels(&mut self, on: bool, now_ms: f64) {
        self.dev_panels = on;
        if !on {
            self.set_gallery(false, now_ms);
        }
        if let Some(body) = self.window.document().as_ref().and_then(Document::body) {
            let _ = body.class_list().toggle_with_force(DEV_PANELS_CLASS, on);
        }
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:dev_panels".to_owned(),
            part: if on { "on" } else { "off" }.to_owned(),
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: 0.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// Sets the picture's patina at `now_ms` (the page's clock), logged as `feel:patina` (part
    /// `patina::log_part`).
    fn set_patina(&mut self, patina: PatinaSettings, now_ms: f64) {
        self.patina = patina;
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:patina".to_owned(),
            part: patina::log_part(&patina),
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: 0.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// Opens or closes the effect gallery (only with the tool panels shown, and the effect library
    /// loaded), logged as `feel:gallery` `on` or `off`.
    fn set_gallery(&mut self, on: bool, now_ms: f64) {
        if on == self.gallery.is_some() {
            return;
        }
        if on {
            let document = self.window.document();
            let (Some(manifest), Some(document)) = (self.stage.library(), document.as_ref()) else {
                return;
            };
            let Some(caption) = element(document, "div", "gallery-caption") else {
                return;
            };
            if document
                .body()
                .and_then(|body| body.append_child(&caption).ok())
                .is_none()
            {
                return;
            }
            self.gallery = Some((Gallery::new(gallery::entries(manifest)), caption));
            // The battle waits on the host while the gallery plays.
            if self.battle.as_ref().is_some_and(|battle| !battle.paused) {
                self.gallery_held = true;
                self.hold_battle(true);
            }
        } else if let Some((_, caption)) = self.gallery.take() {
            caption.remove();
            if self.gallery_held {
                self.hold_battle(false);
            }
        }
        let entry = VfxLogEntry {
            seq: 0,
            recipe: "feel:gallery".to_owned(),
            part: if on { "on" } else { "off" }.to_owned(),
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: 0.0,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry], LogClock::Page);
    }

    /// The gallery's two figures at `now_ms`: the first standing hero and the first standing foe.
    fn gallery_pair(&self, now_ms: f64) -> Option<[(&CombatantView, follow::Figure); 2]> {
        self.gallery.as_ref()?;
        let battle = self.battle.as_ref()?;
        let first = |side: Side| {
            battle.combatants.iter().find_map(|combatant| {
                (combatant.side == side)
                    .then(|| self.camera_figure(combatant, now_ms))
                    .flatten()
                    .map(|figure| (combatant, figure))
            })
        };
        Some([first(Side::Heroes)?, first(Side::Enemies)?])
    }

    /// Plays the gallery's next look at `now_ms` (the stage's clock) when one is due, between its
    /// two figures, and names it in the caption; logged as `gallery:<section>:<id>`.
    fn play_gallery(&mut self, now_ms: f64) {
        let Some([(actor, from), (target, to)]) = self.gallery_pair(now_ms) else {
            return;
        };
        let (actor, target) = (actor.clone(), target.clone());
        let Some(battle) = self.battle.as_ref() else {
            return;
        };
        let grid = battle.grid.clone();
        let Some((gallery, caption)) = &mut self.gallery else {
            return;
        };
        let Some((entry, at, count)) = gallery.due(now_ms) else {
            return;
        };
        let kept = gallery.family().map_or_else(
            || "every family".to_owned(),
            |family| format!("{family} only"),
        );
        caption.set_text_content(Some(&format!(
            "{} ({at} of {count}, {kept}; arrows step and filter, E closes)",
            entry.caption()
        )));
        let line = entry.line(
            self.gallery_seq,
            (&actor.id, [actor.col, actor.row]),
            (&target.id, [target.col, target.row]),
            (grid.cols, grid.rows),
        );
        self.gallery_seq += 1;
        let models = &self.models;
        let place_of = |id: &str| {
            let figure = if id == actor.id {
                from
            } else if id == target.id {
                to
            } else {
                return None;
            };
            let eye = [
                figure.feet[0],
                figure.feet[1] + figure.height_m * EYE_SHARE,
                figure.feet[2],
            ];
            Some((
                Place {
                    base: figure.feet,
                    eye,
                    height_m: figure.height_m,
                    hand: None,
                    chest: models.anchors(id).map(|anchors| anchors.chest),
                },
                now_ms,
            ))
        };
        self.stage.stage(&line, &grid, &place_of, None, now_ms);
        let entry_log = VfxLogEntry {
            seq: line.seq,
            recipe: format!("gallery:{}:{}", entry.section.key(), entry.id),
            part: format!(
                "kind:{}/form:{}/family:{}",
                entry.kind.key(),
                entry.form.key(),
                entry.family
            ),
            phase: VfxPhase::Start,
            at_ms: now_ms,
            duration_ms: gallery::STEP_MS,
            hit: None,
            play_ms: None,
        };
        self.stage.record(vec![entry_log], LogClock::Stage);
    }

    /// Asks the host for dev action `route` on this level, then reads the battle again.
    fn dev_action(&self, route: &'static str) {
        self.post_dev(dev_address(route, &self.level.id));
    }

    /// Asks the host to pause this level's battle, or to run it again.
    fn hold_battle(&self, paused: bool) {
        let address = dev_address(path::PAUSE, &self.level.id);
        self.post_dev(format!("{address}&paused={paused}"));
    }

    /// Posts dev request `address`, then reads the battle again.
    fn post_dev(&self, address: String) {
        let (app, window) = (self.this.clone(), self.window.clone());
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
        let play_ms = self.pause.play_ms(now_ms);
        self.stage.set_play_clock(now_ms, play_ms);
        self.show_narration(play_ms);
        self.tell_landed(play_ms);
        if let Some(lock) = self.perf.take_picked() {
            self.set_lock(lock);
        }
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
            if let Some(controls) = &self.camera_controls {
                self.director.set_settings(controls.read(), self.camera_ms);
            }
            if let Some(controls) = &self.tilt_controls {
                self.tilt_figures = controls.figures.on();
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
        self.intro
            .frame(play_ms, &mut self.director, &self.ladder, &mut self.dice);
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
        let (width, height, css) = canvas_size(&self.window, &self.canvas);
        if (self.canvas.width(), self.canvas.height()) != (width, height) {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);
        let (width, height) = (self.gpu.config.width, self.gpu.config.height);
        // Figures, effects and the follow run on the stage's clock, which a hit-stop or a death
        // beat slows (`cinema`) and a pause stops (`pause`); the frame pacing and the motion blur
        // keep the page's, and idle figures breathe on through a pause.
        let play_ms = self.pause.play_ms(now_ms);
        self.stage.set_play_clock(now_ms, play_ms);
        let breath_ms = self.pause.breath_ms(now_ms);
        self.models.set_breath(breath_ms);
        self.stage.set_breath(breath_ms);
        let stage_ms = self
            .cinema
            .advance(play_ms, &mut self.director, &mut self.stage);
        self.stage.set_stage_clock(now_ms, stage_ms);
        self.camera_ms = stage_ms;
        self.drive_camera(stage_ms, width as f32 / height.max(1) as f32, css);
        self.follow_view_cut(stage_ms);
        self.play_gallery(stage_ms);
        // A dice moment keeps the two-shot: its tray sits in a corner, clear of the pair.
        let clear = matches!(self.grid_hold(), Hold::Clear | Hold::Dice);
        let camera = self.cinema.film(self.camera.frame(width, height), clear);
        self.measure_camera(&camera, css, stage_ms);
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
        self.models
            .receive(&self.gpu.device, &self.gpu.queue, stage_ms);
        let anchors = self.place_figures(stage_ms);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.perf.begin_gpu(&self.gpu.device, &mut encoder, now_ms);
        let cutaway = self.cutaway.as_ref().filter(|_| self.cutaway_on);
        self.splats.set_view_cut(self.view_cut.shown().copied());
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
        self.models
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        self.models.draw(&mut encoder, &targets);
        self.perf.mark_gpu(&mut encoder, "models");
        self.stage
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        let logged_before = self.stage.logged().len();
        self.stage.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &targets,
            stage_ms,
        );
        self.perf.mark_gpu(&mut encoder, "vfx");
        self.play_sound(&camera, css, logged_before, stage_ms, now_ms);
        self.stage.flush_log(now_ms);
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            self.perf.mark_gpu(&mut encoder, "motion blur");
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        self.update_effects(&camera, css, stage_ms);
        // The grid's light gathers round the acting figure.
        let focus = self
            .battle
            .as_ref()
            .and_then(|battle| battle.active.as_ref())
            .and_then(|id| self.movers.get(id))
            .map(|mover| {
                let at = mover.at(stage_ms);
                [at[0], at[2]]
            });
        self.glow.set_focus(focus, now_ms);
        let hold = self.grid_hold();
        if let Some(event) = self.glow.set_hold(hold, now_ms) {
            self.record_glow(event, LogClock::Page);
        }
        self.overlay
            .set_glow(&self.gpu.queue, self.glow.uniform(now_ms));
        self.overlay
            .draw_marks(&mut encoder, marked, &self.gpu.depth);
        self.perf.mark_gpu(&mut encoder, "marks");
        // A pause greys, darkens and softens the stilled battle under its screen, figures too.
        let paused = self.pause.shown(now_ms);
        let (focused, centre, figures) = self.focus_tilt(&camera, css, stage_ms, now_ms);
        let figures = if paused > 0.0 { Vec::new() } else { figures };
        let grade = paused_grade(&self.cinema.grade(&self.grade), paused);
        let tilt = paused_tilt(&focused, paused);
        let pose = self.camera.pose();
        let patina_frame = PatinaFrame {
            time_s: (now_ms / 1000.0) as f32,
            pose,
            parallax: self.parallax.step(pose),
            paused,
        };
        let finish = Finish {
            tilt: &tilt,
            centre,
            figures: &figures,
            grade: &grade,
            raw: blurring && self.shutter.show_velocity,
            patina: patina::uniform(&self.patina, &patina_frame),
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
            play_ms,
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
        let frame_log = self
            .perf
            .log_entries(now_ms, cpu_ms, self.models.drawn_count());
        if !frame_log.is_empty() {
            self.stage.record(frame_log, LogClock::Page);
        }
        self.hud.place_labels(&camera, css.0, css.1, &anchors);
        self.cinema.place(&camera, css, stage_ms);
        self.show_pause(now_ms);
        self.count_frame(now_ms);
        Ok(())
    }

    /// Plays the sounds of the effect parts this frame started (the stage's log past
    /// `logged_before`) and the sounds now due, each placed in stereo where `camera` shows it.
    fn play_sound(
        &mut self,
        camera: &CameraFrame,
        css: (f32, f32),
        logged_before: usize,
        stage_ms: f64,
        now_ms: f64,
    ) {
        let Some(audio) = &mut self.audio else {
            return;
        };
        // The music's battle-start stinger waits for the opening's call for initiative.
        audio.hold_battle_start(self.intro.before_call());
        let parts = self.stage.logged().get(logged_before..).unwrap_or_default();
        let (width, height) = css;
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
            self.overlay
                .set_effects(&self.gpu.device, &self.gpu.queue, &triangles);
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
                self.director
                    .hold(Focus::Combatant(id), "key", self.camera_ms);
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
            "Backquote" | "F2" => {
                self.set_dev_panels(!self.dev_panels, now_ms);
                event.prevent_default();
            }
            "KeyE" if self.dev_panels => self.set_gallery(self.gallery.is_none(), now_ms),
            // Logged as `feel:view_cut` `off` (or its subject) on the next frame.
            "KeyX" if self.dev_panels => self.view_cut.set_enabled(!self.view_cut.enabled()),
            "ArrowRight" | "ArrowLeft" if self.gallery.is_some() => {
                if let Some((gallery, _)) = &mut self.gallery {
                    gallery.step(if code == "ArrowRight" { 1 } else { -1 });
                }
                event.prevent_default();
            }
            "ArrowUp" | "ArrowDown" if self.gallery.is_some() => {
                if let Some((gallery, _)) = &mut self.gallery {
                    gallery.next_family();
                }
                event.prevent_default();
            }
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
                self.director.set_settings(settings, self.camera_ms);
                if let Some(controls) = &self.camera_controls {
                    controls.show(settings);
                }
            }
            "Home" => {
                self.director.hold(Focus::Battle, "key", self.camera_ms);
                event.prevent_default();
            }
            "Tab" => {
                if let Some(id) = self.next_combatant() {
                    self.director
                        .hold(Focus::Combatant(id), "key", self.camera_ms);
                }
                event.prevent_default();
            }
            "KeyC" if self.cutaway.is_some() && self.dev_panels => {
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
            "KeyL" => {
                let full = !self.overlay.full_lines();
                self.overlay.set_full_lines(full);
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
            self.director.manual(self.camera_ms);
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
            let now_ms = app.camera_ms;
            app.director.manual(now_ms);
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
