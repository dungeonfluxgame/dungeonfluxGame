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
use crate::atmosphere::FowGridMapping;
use crate::atmosphere::gpu::AtmosphereStage;
use crate::audio_cues::Anchor;
use crate::audio_mixer::BattleAudio;
use crate::bases::FigureBase;
use crate::camera::{CameraFrame, FIELD_OF_VIEW, OrbitCamera};
use crate::cinema::{Cinema, Landed};
use crate::controls::{Button, Choice, ControlPanel, Slider, Toggle};
use crate::dice_moment::{decided_by, delivering_attack, last_reveal, outcome_at, told_by};
use crate::dice_stage::{BattleThrow, DiceStage};
use crate::director::{Director, Focus};
use crate::effects::{EYE_SHARE, Effects};
use crate::feel::{FeelEvent, FeelSettings};
use crate::figures::{Figure, Pose, add_figure, height_m, label_over_top, modelled_label};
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
use crate::motion_driver::CueMoment;
use crate::overlay::Overlay;
use crate::pacing::{Due, FrameLock, Pacer};
use crate::patina::{self, Parallax, PatinaFrame};
use crate::pause::{
    DemoStart, FADE_MS, PauseChange, PauseClock, PauseSummary, summary as pause_summary,
};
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
use crate::view_cut::{self, CutHole, ViewCutFollow};
use crate::wire::{
    BattleView, CombatantView, CoverView, CreatureSize, CutawaySettings, DevReply, FeedLine,
    FollowSettings, GradeSettings, GridView, InspectView, LevelEntry, LevelList, MotionCueView,
    NarrationView, PatinaSettings, Side, TiltShiftSettings, Tonemap, VfxLogEntry, VfxPhase,
    dev_address, inspect_address, path, state_address,
};
use crate::{fetch, grade, status};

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
/// A fallen figure stands this high for the camera (metres): low, but a body it must not film
/// through or put its lens in.
const LYING_HEIGHT_M: f32 = 0.5;
/// The camera's eye clears the floors within this far (metres, level) of what it films; a stair
/// across the room does not raise it.
const LOCAL_FLOOR_M: f32 = 4.0;
/// The start of the follow's subject key for the battle's closing shot of its winners.
const SURVIVORS_KEY: &str = "survivors:";
/// Conditions that are a stance held only while the battle runs (a dodge): at its end the
/// survivors drop them and stand at rest.
const BATTLE_STANCES: &[&str] = &["dodging"];
/// What comes before a two-shot's target id in its camera key: `<actor>/target:<id>`.
const TARGET_KEY: &str = "/target:";
/// A camera subject is measured on the screen this long after its glide, in milliseconds.
const CAMERA_SETTLE_MS: f64 = 200.0;
/// A figure in the camera's way (`follow::in_the_way`) fades to this share, over this long in
/// milliseconds, and back as it clears; its name plate dims under `PLATE_FADED_UNDER`. It goes
/// whole: a figure's fade dithers it away, and one left part faded reads as a stipple patch.
const IN_THE_WAY_FADE: f32 = 0.0;
const PLATE_FADED_UNDER: f32 = 0.6;
/// The gallery's feed lines are numbered from here, clear of the battle's own.
const GALLERY_FIRST_SEQ: u64 = 1 << 40;
/// Safe area for the roll result ribbon at the lower left.
const RESULT_CORNER: [f32; 4] = [0.0, 0.69, 0.35, 1.0];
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

/// Starts the page once the module is loaded: dispatches to the Character Creator (`creator.rs`)
/// when `#creator-stage` is present, otherwise starts the full battlefield page.
#[wasm_bindgen(start)]
pub fn start() {
    crate::wake_lock::enable();
    spawn_local(async {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        if document.get_element_by_id("creator-stage").is_some() {
            if let Err(problem) = crate::creator::run(&document).await {
                web_sys::console::error_1(&format!("CREATOR failed: {problem}").into());
            }
            return;
        }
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

pub(crate) struct Gpu {
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) view_format: wgpu::TextureFormat,
    pub(crate) depth: wgpu::TextureView,
    /// Whether the device has timestamp queries (GPU timing).
    pub(crate) timestamps: bool,
}

/// Third-person WASD movement + rear-camera follow mode (toggled with `B`).
#[derive(Default)]
struct RearControl {
    active: bool,
    actor: Option<String>,
    position: [f32; 3],
    vel: [f32; 2],
    heading: f32,
    distance_m: f32,
    started_ms: f64,
    stopped_ms: Option<f64>,
    speed_m_s: f32,
    sprinting: bool,
    crouching: bool,
    /// Held keys: `[W, S, A, D, Shift, Ctrl]`.
    keys: [bool; 6],
    last_ms: f64,
}

const REAR_CONTROL_HINT: &str = "Rear Control (B exit · WASD move · Shift sprint · Ctrl crouch · LMB attack · RMB shield · Drag orbit · Tab switch)";

struct App {
    window: Window,
    canvas: HtmlCanvasElement,
    /// The camera telemetry last written on the canvas (`publish_camera`), so it is written only
    /// when it changes.
    camera_telemetry: Vec<(&'static str, String)>,
    gpu: Gpu,
    level: LevelEntry,
    splats: SplatLevel,
    overlay: Overlay,
    /// When the grid's golden lines show, dim and ripple (`grid_glow`).
    glow: GridGlow,
    hud: Hud,
    perf: PerfPanel,
    pacer: Pacer,
    native_resolution: bool,
    /// The roof cutaway over the battle area (none without a fight), and whether it is on.
    cutaway: Option<Cutaway>,
    cutaway_on: bool,
    /// The cut through the scan between the camera and what it films (`view_cut`), and when it
    /// was last eased, on the stage's clock.
    view_cut: ViewCutFollow,
    view_cut_ms: f64,
    camera: OrbitCamera,
    director: Director,
    rear: RearControl,
    /// The stage's clock at the last frame, which the camera and its director run on: input
    /// holds the camera on it, so a pause or a slowed beat does not stretch the hold.
    camera_ms: f64,
    /// Whether the tool panels are on the screen (`set_dev_panels`).
    dev_panels: bool,
    /// Opt-in TV cast review. Tab holds a portrait without resuming the action camera.
    cast_review: bool,
    /// What the camera films now, for its `feel:camera` log lines.
    camera_shot: Option<CameraShot>,
    planned_shot: Option<PlannedShot>,
    /// Individual strikes of the active turn, on the stage clock.
    exchange: follow::Exchange,
    letterboxed: bool,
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
    /// Opt-in demo playback, consumed once the opening view is loaded.
    demo_start: DemoStart,
    controls: ControlPanel,
    camera_controls: Option<CameraControls>,
    /// The camera's feel, the stage's clock and the floating numbers.
    cinema: Cinema,
    /// The battle's sound (`audio_mixer`); `None` when the page refused its controls.
    audio: Option<BattleAudio>,
    muted: bool,
    post: PostPass,
    motion_blur: MotionBlur,
    tilt: TiltShiftSettings,
    tilt_controls: Option<TiltControls>,
    tilt_override: bool,
    /// Whether the tilt-shift focuses on the figures (`focus`), its band as it eases, and the
    /// band last logged as `feel:focus`.
    tilt_figures: bool,
    focus_band: Option<FocusEase>,
    focus_logged: Option<(String, Band)>,
    grade: GradeSettings,
    grade_controls: Option<GradeControls>,
    print: crate::look::FilmPrint,
    shutter: ShutterSettings,
    shutter_controls: Option<ShutterControls>,
    /// The picture's patina (`patina`), its tool panel section and the motes' camera slide.
    patina: PatinaSettings,
    patina_controls: Option<PatinaControls>,
    parallax: Parallax,
    /// The last frame's view-projection and when it was drawn, for the motion blur.
    previous_view: Option<(Mat4, f64)>,
    /// Where each figure stood and faced on the last frame drawn, by id, for its motion.
    wildlife: crate::wildlife::Wildlife,
    figures_at_ms: f64,
    wolf_falls: BTreeMap<String, crate::battle_cast::WolfFall>,
    figures_drawn: BTreeMap<String, ([f32; 3], f32)>,
    /// The newest feed event before the active combatant's turn began.
    turn_started_seq: u64,
    /// The newest battle read from the host.
    battle: Option<BattleView>,
    /// Each combatant's figure movement, by id.
    movers: BTreeMap<String, Mover>,
    /// The newest feed event the figures have acted out.
    acted_seq: u64,
    /// Number of new foes and when the live announcement expires on the play clock.
    reinforcement_notice: Option<(Vec<String>, f64)>,
    reinforcement_shot: Option<ReinforcementShot>,
    /// The newest motion cue (`wire::MotionCueView::id`) given to the figures, so none plays
    /// twice.
    cued_id: u64,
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
    told_active: Option<String>,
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
    review: crate::review::Review,
    /// The rigged figures (`model_stage`).
    models: ModelStage,
    scene_fx: crate::battle_scene::BattleScene,
    /// Generation of the last level skybox cubemap uploaded into `models`'s PBR IBL environment.
    pbr_env_gen: u64,
    /// Depth-reconstructed volumetric height fog, 3D dust motes, and League-of-Legends Fog of War.
    atmosphere: AtmosphereStage,
    atmo_last_ms: f64,
    /// The dice played directly on the scene floor (`dice_stage`).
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
    // A shared package can serve a live demo and paused review checkpoints.
    // An explicit URL option takes precedence over the demo port.
    let autoplay_pending = !dev_panels
        && query.as_ref().and_then(|q| q.get("autoplay")).map_or_else(
            || {
                canvas
                    .get_attribute("data-autoplay-port")
                    .is_some_and(|port| {
                        !port.is_empty() && window.location().port().ok().as_ref() == Some(&port)
                    })
            },
            |v| v == "1",
        );
    let demo_start = if autoplay_pending {
        DemoStart::Waiting(None)
    } else {
        DemoStart::Off
    };
    let native_resolution = asked("native");
    let (width, height, _) = canvas_size(&window, &canvas);
    let (width, height) = crate::battle_cast::render_size(
        width,
        height,
        battle.as_ref().map_or(0, |b| b.combatants.len()),
        lock,
        native_resolution,
        false,
    );
    canvas.set_width(width);
    canvas.set_height(height);
    let gpu = Gpu::new(&canvas, width, height)
        .await
        .map_err(|problem| format!("{NO_WEBGPU} ({problem})"))?;
    let outdoors = battle
        .as_ref()
        .ok()
        .and_then(|b| b.scene.as_ref())
        .is_some_and(|s| s.outdoors);
    let splats = SplatLevel::load_scene(&gpu.device, &gpu.queue, SCENE_FORMAT, &level, outdoors)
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
    let tilt_override = crate::look::TILT_PARAMETERS
        .into_iter()
        .any(|key| address(key).is_some());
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
    let print = crate::look::FilmPrint::read(address);
    let grade_controls = GradeControls::new(&mut controls, &grade, print);
    let shutter_controls = ShutterControls::new(&mut controls, &shutter);
    let patina = scene.and_then(|scene| scene.patina).unwrap_or_default();
    let patina_controls = PatinaControls::new(&mut controls, &patina);
    let cinema = Cinema::new(
        document,
        &mut controls,
        feel_from_query(FeelSettings::default(), address),
    );
    // Silent review must also work in browsers that allow autoplay and
    // stay silent after a click. Do not create a mixer or unlock listeners.
    let hard_muted = asked("mute");
    let mut audio = if hard_muted {
        None
    } else {
        BattleAudio::new(document, &mut controls, &level.id)
    };
    let muted = true;
    if let Some(audio) = &mut audio {
        audio.set_muted(muted);
    }
    let mut post = PostPass::new(&gpu.device, gpu.view_format);
    let edges = address("edges")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.8);
    post.scene_edges(&mut controls, edges);
    post.set_film(print.strength, print.fantasy);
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
    let mut models = ModelStage::new(&gpu.device, &gpu.queue);
    let mut lighting = crate::pbr::PbrLightSettings {
        sweat_intensity: 0.72,
        sweat_beads: 0.88,
        sweat_flow: 0.8,
        sweat_skin_focus: 0.85,
        ..Default::default()
    };
    crate::creator::shadows::stage_sun(document, &level.id, &mut lighting);
    models.set_pbr_settings(&gpu.queue, lighting);
    models.set_prefer_high_poly_weapons(true);
    models.add_controls(&mut controls);
    let scene_fx = crate::battle_scene::BattleScene::new(&gpu, &models);
    let atmosphere = AtmosphereStage::new(&gpu.device, &gpu.queue);
    let dice = DiceStage::new(&gpu.device, &gpu.queue, document, SCENE_FORMAT, &level.id);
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
        camera_telemetry: Vec::new(),
        gpu,
        level,
        splats,
        overlay,
        glow: GridGlow::default(),
        hud,
        perf,
        pacer: Pacer::new(lock),
        native_resolution,
        cutaway,
        cutaway_on: cutaway_settings.on,
        view_cut: ViewCutFollow::default(),
        view_cut_ms: 0.0,
        camera,
        director,
        rear: RearControl::default(),
        camera_ms: 0.0,
        dev_panels,
        cast_review: asked("cast"),
        camera_shot: None,
        planned_shot: None,
        exchange: follow::Exchange::default(),
        letterboxed: false,
        in_the_way: BTreeMap::new(),
        in_the_way_ms: 0.0,
        gallery: None,
        gallery_seq: GALLERY_FIRST_SEQ,
        gallery_held: false,
        demo_start,
        controls,
        camera_controls,
        post,
        motion_blur,
        tilt,
        tilt_controls,
        tilt_override,
        tilt_figures: true,
        focus_band: None,
        focus_logged: None,
        grade,
        grade_controls,
        print,
        shutter,
        shutter_controls,
        patina,
        patina_controls,
        parallax: Parallax::default(),
        previous_view: None,
        wildlife: Default::default(),
        figures_at_ms: 0.0,
        wolf_falls: BTreeMap::new(),
        figures_drawn: BTreeMap::new(),
        turn_started_seq: 0,
        battle: None,
        movers: BTreeMap::new(),
        acted_seq: 0,
        reinforcement_notice: None,
        reinforcement_shot: None,
        cued_id: 0,
        held_poses: BTreeMap::new(),
        narration_taken: 0,
        narration_due: None,
        caption_shown: None,
        told: Vec::new(),
        told_reveals: Vec::new(),
        told_at_ms: 0.0,
        told_active: None,
        pause: PauseClock::default(),
        pause_page,
        pause_told: None,
        figures_stale: false,
        effects: Effects::default(),
        effects_drawn: false,
        stage,
        review: crate::review::Review::new(
            js_sys::Date::now() as u64,
            matches!(
                window.location().hostname().as_deref(),
                Ok("127.0.0.1" | "localhost" | "[::1]")
            ) && query.as_ref().and_then(|q| q.get("review")).as_deref() != Some("0"),
        ),
        models,
        scene_fx,
        pbr_env_gen: 0,
        atmosphere,
        atmo_last_ms: 0.0,
        dice,
        cinema,
        audio,
        muted,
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
/// The camera's goal as planned for a shot, kept while the shot lasts so the camera never searches
/// its turns again mid-shot (a walk step or its own glide would flip it round the table): its key
/// (the shot's, or `battle` for Home's overview), the view's aspect, how many figures stand and
/// lie when it is an overview, where its actor's feet stood (the goal follows a walker by that
/// much, its turn, tilt and distance held) and the pose.
struct PlannedShot {
    // Captured at contact. Initiative can advance before the body settles.
    fall_partner: Option<String>,
    /// The receiver's first frame after a physical flight. Ground dice must
    /// land here, not under the moving close-up camera.
    receive: Option<follow::Pose>,
    // Entrance point and contact time, latched once at the incoming cut.
    incoming: Option<([f32; 3], f64)>,
    wide_launch: bool,
    // Fixed at the start of the shot. Never change sides during the crane.
    arrival: Option<(follow::Pose, [f32; 3])>,
    take: Option<follow::Take>,
    start: follow::Pose,
    since_ms: f64,
    contact_ms: Option<f64>,
    lens_from: [f32; 2],
    key: String,
    aspect: f32,
    figures: (usize, usize),
    feet: [f32; 3],
    pose: follow::Pose,
}

impl PlannedShot {
    fn sample(
        &self,
        camera: &mut OrbitCamera,
        feet: [f32; 3],
        now_ms: f64,
        glide: f32,
    ) -> follow::Pose {
        let elapsed = (now_ms - self.since_ms).max(0.);
        // The analytical critical spring stays in phase with the distance spring, even
        // when one of the two lenses is much longer than the other.
        let x = (elapsed as f32 * 0.006 / glide.max(0.001)).min(30.);
        let zoom = 1. - (1. + x) * (-x).exp();
        let mut pose = self.pose;
        let (mut fov, mut aperture) = (FIELD_OF_VIEW, 5.6);
        if let Some(take) = self.take {
            let t = take.shot_phase(elapsed, self.contact_ms.map(|at| now_ms - at));
            pose = take.drift(follow::Take::travel(self.start, self.pose, t), elapsed);
            fov = take.opening_fov(t);
            aperture = take.iris(t);
            if self.wide_launch
                && let Some(release) = self.contact_ms
            {
                // Open the 62 mm portrait to roughly 42 mm through release.
                // Keep the eye on the checked path while revealing the flight.
                let u = ((now_ms - release + 460.) / 550.).clamp(0., 1.) as f32;
                let reveal = u * u * (3. - 2. * u);
                fov *= 1. + 0.46 * reveal;
                aperture += 1.6 * reveal;
            }
            if take.impact_strength() > 0.
                && self.aspect >= 1.2
                && let Some(contact) = self.contact_ms
            {
                // Rack the zoom across contact, then return enough space for
                // the reaction and the next die. Headroom limits the crop.
                pose = take.impact_pose(pose, now_ms - contact);
                let punch = take.impact_zoom(now_ms - contact) * take.impact_strength();
                fov *= 1. - 0.16 * punch;
                aperture += 0.40 * punch;
            }
        }
        camera.fov = self.lens_from[0] + (fov - self.lens_from[0]) * zoom;
        camera.aperture = self.lens_from[1] + (aperture - self.lens_from[1]) * zoom;
        pose.target = std::array::from_fn(|axis| pose.target[axis] + feet[axis] - self.feet[axis]);
        pose
    }
}

struct ReinforcementShot {
    ids: Vec<String>,
    until_ms: f64,
}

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
    // The rules square remains centred even when the last foot plant is offset.
    square: [f32; 3],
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
    aim: crate::motion::Aim,
    /// The point a resting defender watches while an enemy closes.
    watch_target: Option<[f32; 3]>,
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
    fn standing(at: [f32; 3], facing: [f32; 3]) -> Self {
        Self {
            square: at,
            walk: Walk::still(at),
            lunge: None,
            heading: heading_between(at, facing).unwrap_or(0.0),
            pace: None,
            face: None,
            foe: None,
            aim: Default::default(),
            watch_target: None,
            turned_ms: None,
        }
    }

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
    fn turn(&mut self, now_ms: f64, foe_heading: Option<f32>, stands: bool, in_duel: bool) {
        let elapsed_s = (now_ms - self.turned_ms.unwrap_or(now_ms)).max(0.0) as f32 / 1000.0;
        self.turned_ms = Some(now_ms);
        if let Some(lunge) = self.lunge.filter(|lunge| lunge.active(now_ms)) {
            self.heading = lunge.heading;
        } else if self.walk.moving(now_ms)
            && let Some(heading) = self.walk.heading(now_ms)
        {
            self.heading = heading;
        } else if (in_duel || self.aim.locked())
            && stands
            && let Some(wanted) = foe_heading
        {
            self.heading = turn_toward(self.heading, wanted, TURN_RADIANS_PER_S * elapsed_s);
        } else if let Some(face) = self
            .face
            .filter(|face| (face.from_ms..face.until_ms).contains(&now_ms))
        {
            self.heading = face.heading;
        } else if let Some(wanted) = foe_heading.filter(|_| stands) {
            // Let the gaze lead the shoulders and the feet. Slow the planted
            // pivot near its target to keep a close pass from snapping the hips.
            let rate = if self.watch_target.is_some() {
                (7. * follow::wrapped(wanted - self.heading).abs()).clamp(0.35, 3.8)
            } else {
                TURN_RADIANS_PER_S
            };
            self.heading = turn_toward(self.heading, wanted, rate * elapsed_s);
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
        crate::battle_cast::art(
            &combatant.id,
            &combatant.kind,
            stage.art_id(&combatant.id, &combatant.kind, combatant.size),
        )
    };
    let mut profile = AnimProfile::from_combatant(&combatant.kind, combatant.visual.as_ref());
    // The default party sheet uses the fighter class for both leads. The
    // archer's role is carried by the seat id, unlike generated NPC archers.
    if (combatant.kind == "fighter_longbow" || combatant.id == "hero_archer")
        && profile.anim_style.is_none()
        && model_url.is_none()
    {
        profile.anim_style = Some("archer".into());
    }
    (model_art, model_url, profile)
}

fn procedural_wolf(c: &CombatantView) -> bool {
    crate::battle_cast::wolf(&c.kind)
        && !c.visual.as_ref().is_some_and(|v| {
            v.standee_url.is_some() || v.portrait_url.is_some() || v.model_url.is_some()
        })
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

/// A staff's cast travels across the torso. The camera and the spell
/// origin must agree on whether the figure carries one.
fn staff_caster(actor: &CombatantView) -> bool {
    actor
        .visual
        .as_ref()
        .and_then(|v| v.loadout.as_ref())
        .is_some_and(|held| {
            [held.main_hand.as_deref(), held.focus.as_deref()]
                .into_iter()
                .flatten()
                .filter_map(crate::weapons::srd_weapon_spec)
                .any(|spec| spec.class == df_rig::WeaponClass::Staff)
        })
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
    rear: Toggle,
    glide: Slider,
    resume: Slider,
    margin: Slider,
}

impl CameraControls {
    fn new(panel: &mut ControlPanel, settings: FollowSettings) -> Option<Self> {
        let section = panel.section("Camera")?;
        Some(Self {
            follow: panel.toggle(&section, "Follow (V)", settings.enabled)?,
            rear: panel.toggle(&section, "Rear WASD (B)", false)?,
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
    lens: Toggle,
    aperture: Slider,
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
    film_stock: Choice,
    film_mix: Slider,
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
    fn new(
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

/// The motion-blur section of the settings panel.
struct ShutterControls {
    #[allow(dead_code)]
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
pub(crate) fn canvas_size(window: &Window, canvas: &HtmlCanvasElement) -> (u32, u32, (f32, f32)) {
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
    pub(crate) async fn new(
        canvas: &HtmlCanvasElement,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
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

    pub(crate) fn resize(&mut self, width: u32, height: u32) {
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
        let newest_seq = battle.feed.last().map_or(0, |line| line.seq);
        if crate::pause::stale_snapshot(
            self.battle
                .as_ref()
                .and_then(|b| b.music.as_ref())
                .map(|m| m.epoch),
            battle.music.as_ref().map(|m| m.epoch),
            self.acted_seq,
            newest_seq,
        ) {
            if self.review.enabled {
                self.review.clock(page_ms, self.pause.play_ms(page_ms));
                self.review.note(
                    self.acted_seq,
                    "stale_snapshot",
                    format!("ignored:{newest_seq}/cursor:{}", self.acted_seq),
                );
            }
            return;
        }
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
            if !paused && self.demo_start != DemoStart::Off {
                self.pause.finish_loading();
            }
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
        self.review.clock(page_ms, now_ms);
        self.review
            .state(self.battle.as_ref(), &battle, self.acted_seq);
        // The first read and a restarted battle's first play no cue of a line already shown.
        let cues_catch_up = self.battle.is_none() || newest_seq < self.acted_seq;
        // A restarted battle counts its events from 1 again: nothing of it is acted out twice.
        let fresh: Vec<_> = if newest_seq < self.acted_seq {
            self.cued_id = 0;
            self.effects.clear_marks();
            self.stage.clear();
            self.glow.arrivals.clear();
            self.movers.clear();
            self.models.reset_aim();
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
            self.exchange.clear();
            self.turn_started_seq = if newest_seq < self.acted_seq {
                0
            } else {
                self.acted_seq
            };
        }
        let wave = crate::motion::reinforcement_wave(
            &fresh,
            cues_catch_up || self.acted_seq == 0 || battle.paused || battle.phase != "running",
        );
        if cues_catch_up || battle.phase != "running" {
            self.reinforcement_notice = None;
            self.reinforcement_shot = None;
        }
        if !wave.is_empty() {
            let ids: Vec<_> = wave.iter().filter_map(|line| line.actor.clone()).collect();
            // Hold through the grouped initiative roll. A new attack takes
            // priority if the server advances before the dice leave the field.
            let hold_ms = battle
                .dice_rolls
                .iter()
                .find(|roll| {
                    roll.kind == crate::dice_roll::RollKind::Initiative && roll.seq > wave[0].seq
                })
                .map_or(1800., |roll| f64::from(roll.moment_ms).clamp(1800., 2850.));
            self.reinforcement_notice = Some((ids.clone(), now_ms + hold_ms));
            // Automatic inserts respect a held shot and a manually operated camera.
            if !self.intro.is_playing() && self.director.focus() == &Focus::Follow {
                self.reinforcement_shot = Some(ReinforcementShot {
                    ids,
                    until_ms: self.camera_ms + hold_ms,
                });
            }
        } else if active_changed
            && !self.intro.is_playing()
            && self
                .exchange
                .contact()
                .is_none_or(|(_, at)| self.camera_ms >= at + 350.0)
        {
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
        let quiet =
            self.intro.is_playing() || battle.opening.is_some() || self.director.filming_fall();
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
        let new_opening = battle.opening.as_ref().is_some_and(|opening| {
            self.battle
                .as_ref()
                .and_then(|b| b.opening.as_ref())
                .is_none_or(|old| old.number != opening.number)
        });
        if new_opening || heard_seq == 0 {
            let opening = battle.opening.as_ref().is_some_and(|opening| {
                let beats = crate::intro::plan(&opening.cards, 0);
                beats.iter().any(|beat| {
                    beat.beat == crate::intro::Beat::Throw
                        && opening.played_ms.unwrap_or(0) <= beat.start_ms
                })
            });
            let first_roll = battle.opening.is_none()
                && battle.round == 1
                && battle.feed.iter().any(|line| line.kind == "initiative")
                && battle.feed.iter().all(|line| {
                    matches!(
                        line.kind.as_str(),
                        "battle_start"
                            | "initiative"
                            | "initiative_order"
                            | "round_start"
                            | "turn_start"
                    )
                });
            self.wildlife
                .begin_encounter(opening || first_roll, battle.scene.as_ref());
        }
        // Every roll still to land, earlier reads' among them: an outcome in this read may wait
        // for a roll queued before it.
        let mut reveals = self.dice.reveals(now_ms);
        if heard_seq == 0 {
            // The page's first read, a restarted battle or a replay moved: nothing waits.
            self.held_poses.clear();
            self.wolf_falls.clear();
            self.narration_due = None;
            self.narration_taken = 0;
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
        let mut arrivals = Vec::new();
        for combatant in &battle.combatants {
            let to = place(combatant);
            let (model_art, model_url, profile) = combatant_model_target(&self.stage, combatant);
            if let Some(url) = model_url {
                self.models
                    .want_custom_model(url, profile.species_id.as_deref(), combatant.size);
            } else if let Some(art) = model_art {
                self.models.want(art);
            }
            // Seed a newly seen actor at the approach square so its single
            // stride shares the regular foot timing, route and landing pulse.
            let mut stagger_ms = 0.;
            let previous = self.movers.remove(&combatant.id).or_else(|| {
                let (start, delay) = crate::motion::reinforcement_entry(&wave, combatant, grid)?;
                stagger_ms = delay;
                Some(Mover::standing(start, to))
            });
            let landing = |from| {
                if combatant.hit_points > 0
                    && let Some(body) = battle
                        .combatants
                        .iter()
                        .find(|other| other.hit_points <= 0 && covers(grid, other, to))
                {
                    let chest = self.models.anchors(&body.id).map(|a| a.chest);
                    crate::motion::beside_fallen(to, from, chest, grid.square_m)
                } else {
                    to
                }
            };
            let mover = match previous {
                Some(mover) if mover.square == to => mover,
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
                                .skip(usize::from(line.kind == "reinforcement"))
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
                    // Preserve the rules path before collision avoidance moves
                    // the visual waypoints sideways around other characters.
                    let route = (walked > 0).then(|| {
                        std::iter::once(mover.square)
                            .chain(points.iter().copied())
                            .map(|point| [point[0], point[2]])
                            .collect()
                    });
                    let last_step = points.iter().rev().nth(1).copied().unwrap_or(start);
                    around_occupied(start, &mut points, &occupied, grid.square_m * AROUND_SHARE);
                    if let Some(end) = points.last_mut() {
                        *end = landing(last_step);
                    }
                    // An attack made before the move is acted out first: the walk waits for its
                    // lunge.
                    let walk_ms = if attacks_before_moving(&fresh, &combatant.id, ATTACK_EVENT) {
                        now_ms + LUNGE_MS
                    } else {
                        now_ms + stagger_ms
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
                    if let Some(audio) =
                        self.audio.as_mut().filter(|_| walked > 0 && pace.is_none())
                    {
                        audio.walk(&combatant.id, walk_ms, walked, step_ms);
                    }
                    let mut walk = Walk::along(start, &points, walk_ms);
                    if pace.is_some() {
                        walk = walk.travel_on_grid(step_ms, grid.square_m);
                    }
                    if self.review.enabled
                        && let Some(line) = fresh.iter().rev().find(|line| {
                            line.actor.as_ref() == Some(&combatant.id) && !line.path.is_empty()
                        })
                    {
                        self.review.note(
                            line.seq,
                            "travel",
                            format!(
                                "id:{}/start:{walk_ms:.1}/end:{:.1}/step:{step_ms:.1}/\
                                 squares:{walked}",
                                combatant.id,
                                walk.finished_ms()
                            ),
                        );
                    }
                    if let Some(route) = route
                        && let Some(event) = self.glow.arrivals.schedule(
                            route,
                            grid.square_m,
                            combatant.size.squares(),
                            walk_ms,
                            walk.finished_ms(),
                        )
                    {
                        arrivals.push(event);
                    }
                    Mover {
                        square: to,
                        walk,
                        lunge: None,
                        heading: mover.heading,
                        pace,
                        face: None,
                        foe: mover.foe,
                        aim: mover.aim,
                        watch_target: None,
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
                        square: to,
                        ..Mover::standing(landing(to), facing)
                    }
                }
            };
            movers.insert(combatant.id.clone(), mover);
        }
        for event in arrivals {
            self.record_glow(event, LogClock::Stage);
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
            if line
                .shots
                .iter()
                .any(|shot| shot.target == *target && shot.hit == Some(false))
                && combatants
                    .get(target.as_str())
                    .is_some_and(|c| procedural_wolf(c))
            {
                self.wolf_falls
                    .entry(target.clone())
                    .or_default()
                    .evade(outcome_at(&reveals, line.seq).unwrap_or(started_ms + 180.));
            }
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
                // The fitted animation already transfers weight. Translating it a
                // second time makes a ranged actor hop and pushes a melee actor through
                // a nearby target. Keep the miniature lunge for sprite stand-ins.
                let animated = target_of(attacker)
                    .is_some_and(|(target, _)| self.models.is_ready_for(target.0, target.1));
                mover.lunge = (!animated).then_some(Lunge {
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
        let mut aims = Vec::new();
        // When each modelled caster's spell leaves its hands: its effects in the read wait for it.
        let mut released: BTreeMap<String, f64> = BTreeMap::new();
        // Use rendered heights for both ends of a shot. The wolf's withers
        // are well below the generic eye line of a Medium biped.
        let heights: BTreeMap<_, _> = combatants
            .iter()
            .map(|(&id, c)| (id, self.figure_height_m(c)))
            .collect();
        for (index, line) in marked.iter().enumerate() {
            let walked = |id: &str| {
                let mover = movers.get(id)?;
                let height = *heights.get(id)?;
                let (mut eye, ready_ms) = if moves_after(marked, index, id) {
                    (mover.walk.at(now_ms), now_ms)
                } else {
                    (
                        mover.walk.destination(),
                        mover.walk.finished_ms().max(now_ms),
                    )
                };
                eye[1] += height * EYE_SHARE;
                Some((eye, height, ready_ms))
            };
            // The actor starts acting once it has walked; a modelled one's spell or missile shows
            // at its release, its blow as the strike lands.
            let acts = feed_acts(line);
            let acting = acts.iter().find(|act| act.role == Role::Actor);
            // What the line shows waits for the roll that decides it: a modelled actor's effect
            // leaves its body as the die lands, a sprite's starts then; a hurt waits for the roll
            // that hit (the one before its damage roll).
            let landed_ms = if line.kind == DAMAGE_EVENT {
                outcome_at(&reveals, line.seq)
                    .filter(|_| {
                        battle.dice_rolls.iter().any(|r| {
                            r.seq == line.seq
                                && (r.area_cast.is_some()
                                    || self.stage.landings().iter().any(|l| {
                                        l.target == r.target
                                            && l.seq < line.seq
                                            && l.kind == crate::vfx_play::LandingKind::Strike
                                    }))
                        })
                    })
                    .or_else(|| outcome_at(&reveals, line.seq.saturating_sub(1)))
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
                let contact = if line.kind == ATTACK_EVENT
                    && line
                        .cue
                        .as_ref()
                        .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
                {
                    crate::dice_moment::melee_reveal(&battle.dice_rolls, &reveals, line.seq)
                } else {
                    None
                };
                contact.or_else(|| outcome_at(&reveals, decider))
            };
            let leaves = acting.and_then(|act| {
                let (target, profile) = target_of(&act.id)?;
                leaves_ms(&self.models, target, profile, act.state, line.seq)
            });
            // A model's melee release is contact. Start the short trail before the
            // roll resolves so the die, defence, sound and first impact share a beat.
            let windup = if leaves.is_some()
                && line
                    .cue
                    .as_ref()
                    .is_some_and(|cue| cue.kind == crate::wire::CueKind::Melee)
            {
                BLOW_AT_MS
            } else {
                0.
            };
            let earliest_effect = landed_ms.map(|at| at - windup);
            let acts_ms = line.actor.as_deref().and_then(walked).map(|(_, _, ms)| {
                let start = earliest_effect.map_or(ms, |at| ms.max(at - leaves.unwrap_or(0.0)));
                let Some(lead) = leaves else { return start };
                let contact_lead = lead + windup;
                acts.iter()
                    .filter(|act| matches!(act.state, AnimState::Dodge | AnimState::Parry))
                    .filter_map(|act| {
                        let cue = line.motions.iter().find(|cue| {
                            cue.actor == act.id && !cue.stop && cue.id > self.cued_id
                        })?;
                        let (_, _, ready) = walked(&act.id)?;
                        Some(crate::motion_driver::after_defence_ms(
                            start,
                            contact_lead,
                            ready,
                            cue,
                        ))
                    })
                    .fold(start, f64::max)
            });
            if let (Some(act), Some(acts_ms), Some(leaves)) = (acting, acts_ms, leaves) {
                released.insert(act.id.clone(), acts_ms + leaves);
            }
            let not_before_ms = earliest_effect.unwrap_or(f64::MIN);
            let stood = |id: &str| {
                let (eye, height, ready_ms) = walked(id)?;
                let released_ms = released.get(id).copied().unwrap_or(ready_ms);
                Some((eye, height, ready_ms.max(released_ms).max(not_before_ms)))
            };
            let actor = line.actor.as_deref().and_then(stood);
            // The line of fire and the area's tinted squares are the rules' view (cover, the
            // squares hit): a developer's marks, drawn only with the tool panels. The TV shows the
            // attack's own effect.
            for shot in line.shots.iter().filter(|_| self.dev_panels) {
                if let (Some((from, _, started_ms)), Some((to, height, _))) =
                    (actor, stood(&shot.target))
                {
                    self.effects
                        .add_shot(from, to, height, shot.cover, started_ms);
                }
            }
            if let Some(area) = &line.area
                && (self.dev_panels || self.overlay.full_lines() || self.inspecting)
            {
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
            let aim =
                crate::motion::Aim::action_target(line).or_else(|| spell_subject(line, &battle));
            if let (Some(actor_id), Some(cue)) = (line.actor.as_deref(), line.cue.as_ref()) {
                let impact_ms = actor.map_or(now_ms, |(_, _, start)| start);
                self.models.note_cue(
                    actor_id,
                    cue,
                    aim,
                    impact_ms,
                    matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT),
                    line.shots.iter().any(|shot| shot.hit == Some(false)),
                );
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
                (Some((id, state)), Some((from, height, _)), Some((to, _, _))) => {
                    let base = [from[0], from[1] - height * EYE_SHARE, from[2]];
                    let heading = heading_between(from, to).unwrap_or(0.0);
                    let class = line
                        .cue
                        .as_ref()
                        .and_then(|cue| cue.attack.as_deref())
                        .and_then(crate::weapons::srd_weapon_spec)
                        .or_else(|| {
                            let held = combatants.get(id)?.visual.as_ref()?.loadout.as_ref()?;
                            let slot = match state {
                                AnimState::Ranged | AnimState::Thrown => held.ranged.as_deref(),
                                AnimState::Cast => held.focus.as_deref(),
                                _ => held.main_hand.as_deref(),
                            };
                            crate::weapons::srd_weapon_spec(slot?)
                        })
                        .map(|spec| spec.class);
                    target_of(id)
                        .and_then(|(target, profile)| {
                            self.models.release_point_for(
                                target,
                                profile,
                                (state, line.seq, class),
                                base,
                                heading,
                            )
                        })
                        .or_else(|| {
                            self.models
                                .weapon_anchors(id)
                                .map(|anchors| anchors.tip_world_pos)
                        })
                }
                _ => None,
            };
            let models = &self.models;
            let place_of = |id: &str| {
                let (eye, height_m, ready_ms) = stood(id)?;
                let base = [eye[0], eye[1] - height_m * EYE_SHARE, eye[2]];
                Some((
                    Place {
                        base,
                        eye,
                        height_m,
                        hand: hand.filter(|_| line.actor.as_deref() == Some(id)),
                        chest: models.anchors(id).map(|anchors| anchors.chest).or_else(|| {
                            procedural_wolf(combatants.get(id)?).then_some([
                                base[0],
                                base[1] + height_m * 0.55,
                                base[2],
                            ])
                        }),
                    },
                    ready_ms,
                ))
            };
            let delivery = delivering_attack(marked, index)
                .and_then(|attack| Some((marked[attack].seq, marked[attack].cue.as_ref()?.kind)));
            // Rules emit area saves/damage as following lines, with no shot list.
            // Place the hit effects only on defenders with an actual damage packet.
            let touched: Vec<_> = line
                .area
                .as_ref()
                .map(|area| {
                    battle
                        .combatants
                        .iter()
                        .filter(|c| {
                            battle.dice_rolls.iter().any(|roll| {
                                (roll.area_cast == Some(line.seq)
                                    || (roll.area_cast.is_none()
                                        && roll.seq > line.seq
                                        && area.intersects(c)
                                        && !marked[index + 1..]
                                            .iter()
                                            .take_while(|next| next.seq < roll.seq)
                                            .any(|next| {
                                                matches!(
                                                    next.kind.as_str(),
                                                    ATTACK_EVENT | SPELL_EVENT
                                                )
                                            })))
                                    && roll.kind == crate::dice_roll::RollKind::Damage
                                    && roll.roller == line.actor
                                    && roll.target.as_deref() == Some(c.id.as_str())
                                    && roll.total > 0
                            })
                        })
                        .map(|c| c.id.as_str())
                        .collect()
                })
                .unwrap_or_default();
            // A prone marker is redundant on a body that has just fallen
            // at zero HP. Keep the cue and feed, and mark living prone targets.
            let fallen_marker = line.cue.as_ref().is_some_and(|cue| {
                cue.kind == crate::wire::CueKind::Condition
                    && cue.condition.as_deref() == Some("prone")
            }) && line
                .target
                .as_deref()
                .or(line.actor.as_deref())
                .and_then(|id| combatants.get(id))
                .is_some_and(|c| c.hit_points <= 0);
            if !fallen_marker {
                self.stage
                    .stage(line, grid, &place_of, delivery, now_ms, &touched);
            }
            if self.review.enabled {
                for hit in self.stage.landings().iter().filter(|h| h.seq == line.seq) {
                    self.review.note(
                        line.seq,
                        "landing",
                        format!(
                            "kind:{:?}/target:{}/stage:{:.1}",
                            hit.kind,
                            hit.target.as_deref().unwrap_or("-"),
                            hit.at_ms
                        ),
                    );
                }
            }
            if let Some(area) = &line.area {
                let origin = grid.square_centre_m(area.origin[0], area.origin[1]);
                for hit in self.stage.landings().iter().filter(|hit| {
                    hit.seq == line.seq && hit.kind == crate::vfx_play::LandingKind::Strike
                }) {
                    if let Some(id) = hit.target.as_deref().filter(|id| touched.contains(id)) {
                        self.models.blast_contact(
                            id,
                            origin,
                            actor.map(|(eye, _, _)| eye),
                            hit.at_ms,
                        );
                    }
                }
            }
            if line.kind == ATTACK_EVENT || line.kind == SPELL_EVENT {
                // Reforecast the rest of this read as soon as flight or melee
                // timing is known, before scheduling a second attack or a fall.
                let melee = line
                    .cue
                    .as_ref()
                    .filter(|c| c.kind == crate::wire::CueKind::Melee)
                    .map(|_| line.seq);
                self.dice
                    .record_contacts(self.stage.landings(), now_ms, melee);
                reveals = self.dice.reveals(now_ms);
            }
            // Each modelled figure's part in the line: the actor once it has walked, a target as
            // the blow lands (a hurt waits for its hit flash).
            let ready_ms = actor
                .map_or(now_ms, |(_, _, ready_ms)| ready_ms)
                .max(not_before_ms);
            if matches!(line.kind.as_str(), ATTACK_EVENT | SPELL_EVENT)
                && let (Some(actor_id), Some(aimed)) = (line.actor.as_deref(), aim)
                && let (Some(source), Some(target)) =
                    (combatants.get(actor_id), combatants.get(aimed))
                && source.side != target.side
            {
                let hit = line
                    .shots
                    .iter()
                    .any(|s| s.target == aimed && s.hit == Some(true));
                let through = (acts_ms.unwrap_or(now_ms) + ACT_FACE_MS).max(ready_ms + 1000.);
                let threat = line
                    .cue
                    .as_ref()
                    .filter(|cue| cue.kind == crate::wire::CueKind::Melee)
                    .map(|_| {
                        self.stage
                            .landings()
                            .iter()
                            .find(|strike| {
                                strike.seq == line.seq && strike.target.as_deref() == Some(aimed)
                            })
                            .map_or(ready_ms + BLOW_AT_MS, |strike| strike.at_ms)
                    });
                aims.push((actor_id, aimed, hit, through, threat));
            }
            // A figure the battle scripts cued a motion for plays it in its act's place, at the
            // act's moment; the line's other cues (a cheer, a stop) play once it is shown.
            // TODO(DEV-12): page test that a line's cue replaces its act once, a late cue plays
            // once, and the first read and a restart play none.
            let cued = |cue: &&MotionCueView| cue.id > self.cued_id;
            let mut cues_played = Vec::new();
            for act in &acts {
                let figure = target_of(&act.id);
                let at_ms = match act.role {
                    Role::Actor => acts_ms.unwrap_or(now_ms.max(not_before_ms)),
                    Role::Target => self
                        .stage
                        .landings()
                        .iter()
                        .find(|l| {
                            l.seq == line.seq
                                && l.target.as_deref() == Some(&act.id)
                                && l.kind == crate::vfx_play::LandingKind::Strike
                        })
                        .map_or_else(
                            || {
                                if line.kind == DAMAGE_EVENT && landed_ms.is_some() {
                                    ready_ms
                                } else {
                                    ready_ms + BLOW_AT_MS
                                }
                            },
                            |l| l.at_ms,
                        ),
                };
                let cue = line
                    .motions
                    .iter()
                    .filter(cued)
                    .find(|cue| cue.actor == act.id && !cue.stop);
                let Some(cue) = cue else {
                    let immobilized = act.role == crate::animator::Role::Target
                        && battle.combatants.iter().any(|c| {
                            c.id == act.id
                                && c.conditions
                                    .iter()
                                    .any(|k| matches!(k.as_str(), "paralyzed" | "petrified"))
                        });
                    if immobilized {
                        continue;
                    }
                    if let Some((target, profile)) = figure {
                        let ready = walked(&act.id).map_or(now_ms, |(_, _, at)| at);
                        if self.review.enabled {
                            self.review.note(
                                line.seq,
                                "fallback",
                                format!("actor:{}/anchor:{at_ms:.1}/ready:{ready:.1}", act.id),
                            );
                        }
                        self.models.act_for(
                            &act.id,
                            target,
                            profile,
                            (act.state, line.seq),
                            at_ms,
                            ready,
                        );
                    }
                    continue;
                };
                cues_played.push(cue.id);
                let moment = CueMoment {
                    at_ms,
                    now_ms,
                    role: Some(act.role),
                    fallback: Some((act.state, line.seq)),
                    act_release_ms: None,
                };
                self.review.motion(line.seq, cue, at_ms);
                self.models.cue_for(&act.id, figure, cue, moment);
            }
            for cue in line.motions.iter().filter(cued) {
                if cues_played.contains(&cue.id) {
                    continue;
                }
                let moment = CueMoment {
                    at_ms: ready_ms,
                    now_ms,
                    role: None,
                    fallback: None,
                    act_release_ms: None,
                };
                self.review.motion(line.seq, cue, ready_ms);
                self.models
                    .cue_for(&cue.actor, target_of(&cue.actor), cue, moment);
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
                let chest = |eye: [f32; 3], height: f32| {
                    [eye[0], eye[1] - height * TWO_SHOT_CHEST_DROP, eye[2]]
                };
                let lands_ms = if line
                    .cue
                    .as_ref()
                    .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
                {
                    BLOW_AT_MS
                } else {
                    TWO_SHOT_FLIGHT_MS
                };
                if battle.active.as_deref() == Some(actor_id) {
                    let contact = self
                        .stage
                        .landings()
                        .iter()
                        .filter(|l| {
                            l.seq == line.seq
                                && matches!(
                                    l.kind,
                                    crate::vfx_play::LandingKind::Strike
                                        | crate::vfx_play::LandingKind::Release { .. }
                                        | crate::vfx_play::LandingKind::On
                                )
                        })
                        .map(|l| l.at_ms)
                        .reduce(f64::min)
                        .unwrap_or(ready_ms + lands_ms);
                    let release = line
                        .cue
                        .as_ref()
                        .filter(|cue| {
                            cue.kind == crate::wire::CueKind::Ranged || cue.spell.is_some()
                        })
                        .and_then(|cue| {
                            self.stage
                                .launch_ms(line.seq)
                                .or_else(|| cue.spell.as_ref().map(|_| contact))
                        })
                        .map(|at| at.min(contact));
                    if self.review.enabled {
                        self.review.note(
                            line.seq,
                            "exchange",
                            format!(
                                "release:{:.1}/contact:{contact:.1}/verdict:{:.1}",
                                release.unwrap_or(-1.),
                                outcome_at(&reveals, line.seq).unwrap_or(-1.)
                            ),
                        );
                    }
                    self.exchange.push(line.seq, contact, release);
                    if line.shots.iter().any(|s| s.hit == Some(true)) {
                        self.exchange
                            .mark_hit(outcome_at(&reveals, line.seq).unwrap_or(contact));
                    }
                }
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
        for (actor, target, hit, through, threat) in aims {
            if let Some(contact_ms) = threat
                && let Some(defender) = movers.get_mut(target)
            {
                defender.aim.defend(actor, contact_ms);
            }
            if let Some(mover) = movers.get_mut(actor) {
                mover.aim.attack(target, hit, through);
            }
        }
        // A cue given to a line already shown (the winners' cheer on the battle's last line)
        // plays now.
        let late = battle
            .feed
            .iter()
            .filter(|line| !fresh.iter().any(|shown| shown.seq == line.seq))
            .flat_map(|line| line.motions.iter().map(move |cue| (line.seq, cue)))
            .filter(|(_, cue)| cue.id > self.cued_id && !cues_catch_up);
        for (seq, cue) in late {
            self.review.motion(seq, cue, now_ms);
            let moment = CueMoment {
                at_ms: now_ms,
                now_ms,
                role: None,
                fallback: None,
                act_release_ms: None,
            };
            self.models
                .cue_for(&cue.actor, target_of(&cue.actor), cue, moment);
        }
        self.cued_id = battle
            .feed
            .iter()
            .flat_map(|line| &line.motions)
            .map(|cue| cue.id)
            .fold(self.cued_id, u64::max);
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
        // The wolf flinches on the same clock as the hit verdict.
        for strike in self.stage.landings() {
            if strike.kind == crate::vfx_play::LandingKind::Strike
                && strike.hit == Some(true)
                && let Some(id) = strike.target.as_deref()
                && combatants.get(id).is_some_and(|c| procedural_wolf(c))
            {
                self.wolf_falls
                    .entry(id.to_owned())
                    .or_default()
                    .recoil(strike.at_ms);
            }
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
            reveals: &reveals,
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
        if self.review.enabled {
            for line in &fresh {
                if let Some(at) = outcome_at(&reveals, line.seq) {
                    self.review
                        .note(line.seq, "verdict", format!("play:{at:.1}"));
                }
            }
        }
        let all_landed_ms = last_reveal(&self.dice.reveals(now_ms));
        self.hold_narration(battle.narration.as_ref(), all_landed_ms, now_ms);
        let fow_mapping = FowGridMapping::from_grid(&battle.grid, battle.visibility.is_some());
        self.atmosphere.set_visibility(
            &self.gpu.device,
            &self.gpu.queue,
            battle.visibility.as_ref(),
            fow_mapping,
        );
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
        self.told_active = told.active.clone();
        // A row's status glyphs changing is logged as `feel:status_glyphs`.
        if self.review.enabled {
            for c in &told.combatants {
                let Some(prev) = self.told.iter().find(|p| p.id == c.id) else {
                    continue;
                };
                if prev.hit_points != c.hit_points
                    || prev.temporary != c.temporary
                    || prev.conditions != c.conditions
                    || prev.death_saves != c.death_saves
                {
                    let subject = battle.dice_rolls.iter().rev().find(|r| {
                        r.target.as_ref() == Some(&c.id)
                            && r.health.as_ref().is_some_and(|h| {
                                h.after == c.hit_points && h.before == prev.hit_points
                            })
                    });
                    let seq = subject
                        .filter(|_| prev.hit_points != c.hit_points)
                        .map_or(self.acted_seq, |r| r.seq);
                    self.review.note(
                        seq,
                        "shown",
                        format!(
                            "id:{}/from:{}/hp:{}/temp:{}/conditions:{}/saves:{:?}/play:{now_ms:.1}",
                            c.id,
                            prev.hit_points,
                            c.hit_points,
                            c.temporary,
                            c.conditions.join("."),
                            c.death_saves
                        ),
                    );
                }
            }
        }
        let glyphs = self.ladder.show(&told, true);
        self.stage
            .record(glyph_log(&glyphs, now_ms), LogClock::Page);
        self.hud.set_battle(
            &told,
            self.reinforcement_notice
                .as_ref()
                .map_or(&[], |(ids, _)| ids.as_slice()),
        );
        self.pause_told = Some(pause_summary(&told, &self.level.name));
        self.told_at_ms = now_ms;
        // Keep the same intermediate HP steps as the plates in a volley.
        // The result of a later roll must not leak into a stance early.
        self.told = told.combatants;
        if last_reveal(&self.told_reveals).is_none_or(|last_ms| last_ms <= now_ms) {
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
            let level = if self.demo_start == DemoStart::Off && !self.cast_review {
                self.pause.shown(now_ms)
            } else {
                0.
            };
            page.show(told, level);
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
        let expired = self
            .reinforcement_notice
            .as_ref()
            .is_some_and(|(_, until)| now_ms >= *until || self.exchange.contact().is_some());
        if expired {
            self.reinforcement_notice = None;
        }
        if landed || expired {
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
        let previous_ms = std::mem::replace(&mut self.figures_at_ms, now_ms);
        let animating = self.wildlife.active()
            || self.movers.values().any(|mover| mover.animating(now_ms))
            || self.battle.as_ref().is_some_and(|battle| {
                battle
                    .combatants
                    .iter()
                    .any(|c| crate::battle_cast::wolf(&c.kind))
            });
        let mut anchors = BTreeMap::new();
        let Some(battle) = &self.battle else {
            return anchors;
        };
        // The torso, feet, face and held prop all follow the same live target.
        // A roll in progress retains the standing actor until its result is shown.
        let mut faced = Vec::new();
        // While a fall or a death waits for its roll, nobody turns away from the one falling.
        let holding = self
            .held_poses
            .values()
            .any(|&(_, until_ms)| now_ms < until_ms);
        let peaceful = !holding && (battle.phase == "ended" || battle.winner.is_some());
        let duel = self.exchange.contact().and_then(|(seq, at)| {
            let line = battle.feed.iter().find(|line| line.seq == seq)?;
            let recover = if crate::animator::Crossing::applies(line) {
                1020.
            } else {
                585.
            };
            if peaceful || now_ms > at + recover {
                return None;
            }
            (line.cue.as_ref()?.kind == crate::wire::CueKind::Melee).then_some((
                line.actor.as_deref()?,
                crate::motion::Aim::action_target(line)?,
            ))
        });
        let approaches: Vec<_> = battle
            .combatants
            .iter()
            .filter_map(|c| {
                let walk = &self.movers.get(&c.id)?.walk;
                crate::motion::Approach::sample(c, walk, now_ms)
            })
            .collect();
        for combatant in &battle.combatants {
            let Some(current) = self.movers.get_mut(&combatant.id) else {
                continue;
            };
            let was_locked = current.aim.locked();
            current.aim.hold_guard(battle.active.as_deref(), now_ms);
            let awaiting = |id: &str| {
                self.held_poses
                    .get(id)
                    .is_some_and(|(pose, until)| *pose == Pose::Standing && now_ms < *until)
            };
            let foe = current
                .aim
                .select(combatant, &battle.combatants, now_ms, peaceful, awaiting);
            let partner = crate::motion::Aim::duel(combatant, &battle.combatants, duel, awaiting);
            if peaceful || (was_locked && !current.aim.locked()) {
                current.face = None;
                current.lunge = None;
            }
            let stands = pose_shown(&self.held_poses, combatant, now_ms) == Pose::Standing;
            let incoming = if stands
                && partner.is_none()
                && !peaceful
                && !current.aim.locked()
                && !current.animating(now_ms)
                && self.models.watching(&combatant.id)
                && !self.intro.before_call()
            {
                crate::motion::Approach::closest(
                    &approaches,
                    combatant,
                    current.at(now_ms),
                    battle.grid.square_m,
                    current.foe.as_deref(),
                )
            } else {
                None
            };
            let foe = partner.or(incoming).or(foe);
            if foe.is_none() || !stands {
                current.foe = None;
            }
            let foe_at = foe
                .and_then(|foe| self.movers.get(&foe.id))
                .map(|foe| foe.at(now_ms));
            let watch_target = incoming.zip(foe_at).map(|(other, mut at)| {
                at[1] +=
                    self.figure_height_m(other) * if procedural_wolf(other) { 0.72 } else { 0.90 };
                at
            });
            let Some(mover) = self.movers.get_mut(&combatant.id) else {
                continue;
            };
            mover.watch_target = watch_target;
            let foe_heading = foe_at.and_then(|at| heading_between(mover.at(now_ms), at));
            mover.turn(now_ms, foe_heading, stands, partner.is_some());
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
        // A status rune and its turn-order glyph tell the same roll result.
        let visible_conditions =
            |id: &str| self.told.iter().find(|c| c.id == id).map(|c| &c.conditions);
        let ended = peaceful;
        let at_rest: BTreeMap<&str, Vec<String>> = battle
            .combatants
            .iter()
            .filter(|_| ended)
            .map(|combatant| {
                let kept = combatant
                    .conditions
                    .iter()
                    .filter(|condition| !BATTLE_STANCES.contains(&condition.as_str()))
                    .cloned()
                    .collect();
                (combatant.id.as_str(), kept)
            })
            .collect();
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
            let wolf = procedural_wolf(combatant);
            let is_modelled = wolf || self.models.is_ready_for(model_art, model_url);
            bases.push(FigureBase {
                id: &combatant.id,
                centre: base,
                size: combatant.size,
                side: combatant.side,
                acting: battle.active.as_ref() == Some(&combatant.id),
                pose,
                shown: self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0),
            });
            // A plate pinned to the former standing
            // position points at empty air as soon as the physical body rolls away.
            let obscured = self
                .in_the_way
                .get(&combatant.id)
                .is_some_and(|share| *share <= 0.);
            // The turn banner and the roll card identify both sides on
            // close shots. Leave their silhouettes free of duplicate labels.
            let close_action = self
                .planned_shot
                .as_ref()
                .and_then(|shot| shot.take)
                .is_some_and(|take| {
                    matches!(take.name, "draw" | "receive" | "landing")
                        || take.impact_strength() > 0.
                        || (matches!(take.name, "return" | "track")
                            && battle.active.as_ref() != Some(&combatant.id))
                });
            if pose != Pose::Dead && !peaceful && !obscured && !close_action {
                anchors.insert(
                    combatant.id.clone(),
                    if wolf && pose == Pose::Standing {
                        [
                            base[0] + mover.heading.sin() * height_m(combatant.size) * 0.30,
                            base[1] + height_m(combatant.size) * 0.63,
                            base[2] + mover.heading.cos() * height_m(combatant.size) * 0.30,
                        ]
                    } else {
                        label_over_top(base, combatant.size, pose)
                    },
                );
            }
            pictured.push(FigureState {
                id: &combatant.id,
                kind: &combatant.kind,
                base,
                heading: mover.heading,
                size: combatant.size,
                side: combatant.side,
                pose,
                // Keep body effects through inserts. Only screen-facing
                // markers and floor icons are redundant with the portrait.
                close: close_action
                    || self.planned_shot.as_ref().is_some_and(|shot| {
                        shot.take.is_some_and(|t| {
                            matches!(t.name, "entrance" | "cast_portrait" | "landing" | "pass")
                        })
                    }),
                conditions: if obscured {
                    &[]
                } else {
                    at_rest
                        .get(combatant.id.as_str())
                        .or_else(|| visible_conditions(&combatant.id))
                        .unwrap_or(&combatant.conditions)
                },
                modelled: is_modelled,
                travel: mover.walk.travel_frame(previous_ms, now_ms),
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
                    body: !is_modelled
                        && !self.stage.has_art_for(
                            &combatant.id,
                            &combatant.kind,
                            combatant.size,
                            standee_url,
                            has_custom_visual,
                        ),
                };
                let first = triangles.len();
                let wolf_poses = if wolf {
                    let (s, c) = mover.heading.sin_cos();
                    let scale = crate::figures::height_m(combatant.size) / 1.75;
                    let sign = if combatant.id.bytes().last().unwrap_or(0) % 2 == 0 {
                        1.
                    } else {
                        -1.
                    };
                    self.wolf_falls
                        .entry(combatant.id.clone())
                        .or_default()
                        .pair(now_ms, pose != Pose::Standing, sign, |p| {
                            let x = base[0] + scale * (c * p.x + s * p.z);
                            let z = base[2] + scale * (c * p.z - s * p.x);
                            (crate::dice_floor::surface(&battle.grid, x, z).unwrap_or(base[1])
                                - base[1])
                                .clamp(-0.10, 0.10)
                                / scale
                        })
                } else {
                    (None, None)
                };
                if wolf
                    && pose == Pose::Standing
                    && let Some(anchor) = anchors.get_mut(&combatant.id)
                    && let Some(fall) = self.wolf_falls.get(&combatant.id)
                {
                    let local = fall.crown() * (height_m(combatant.size) / 1.75);
                    let (s, c) = mover.heading.sin_cos();
                    *anchor = [
                        base[0] + c * local.x + s * local.z,
                        base[1] + local.y,
                        base[2] + c * local.z - s * local.x,
                    ];
                }
                let draw = |out: &mut Vec<_>, fig: &Figure, ms| {
                    if obscured {
                        return;
                    }
                    if wolf {
                        let offset = mover.lunge.map_or([0.; 3], |lunge| lunge.offset(ms));
                        crate::battle_cast::draw_wolf(
                            out,
                            fig,
                            ms,
                            mover.walk.moving(ms),
                            offset[0].hypot(offset[2]),
                            &combatant.kind,
                            self.models.pbr_environment().settings().key_direction(),
                            if ms == now_ms {
                                wolf_poses.0
                            } else {
                                wolf_poses.1
                            },
                        );
                    } else {
                        add_figure(out, fig);
                    }
                };
                draw(&mut triangles, &figure, now_ms);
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
                draw(
                    &mut before,
                    &Figure {
                        base,
                        heading,
                        ..figure
                    },
                    if then.is_some() { previous_ms } else { now_ms },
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
            self.wildlife.draw(
                &battle.grid,
                now_ms,
                previous_ms,
                self.models.pbr_environment().settings().key_direction(),
                &mut triangles,
                &mut previous,
            );
            self.overlay
                .set_figures(&self.gpu.device, &self.gpu.queue, &triangles, &previous);
        }
        // Rings mark the tactical square. A close lens on a planted step
        // should show the actual feet and contact shadows instead.
        let close_action = !self.inspecting
            && !self.overlay.full_lines()
            && !matches!(self.director.focus(), Focus::Free | Focus::Battle)
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some());
        self.overlay.set_bases(
            &self.gpu.device,
            &self.gpu.queue,
            if peaceful || close_action {
                &[]
            } else {
                &bases
            },
            battle.grid.square_m,
            now_ms,
        );
        self.stage.set_figures(&pictured, now_ms);
        let insert = match self.director.current(now_ms) {
            Focus::Combatant(id) => battle
                .combatants
                .iter()
                .find(|c| &c.id == id)
                .map(|c| c.id.as_str()),
            _ => None,
        };
        let flight = self.exchange.contact().and_then(|(seq, at)| {
            let left = at - now_ms;
            if !(-720.0..1000.0).contains(&left) {
                return None;
            }
            let line = battle.feed.iter().find(|l| l.seq == seq)?;
            if line.cue.as_ref()?.kind != crate::wire::CueKind::Ranged {
                return None;
            }
            let actor = line.actor.as_deref()?;
            let source = self.movers.get(actor)?.at(now_ms);
            let target = self
                .movers
                .get(crate::motion::Aim::action_target(line)?)?
                .at(now_ms);
            let side = battle.combatants.iter().find(|c| c.id == actor)?.side;
            Some((source, target, side, left))
        });
        // The host may deliver a whole action surge in one tick. Bind to
        // the filmed roll and roles, never the last cue in the batch.
        let exchange = self.exchange.contact().and_then(|(seq, at)| {
            let line = battle.feed.iter().find(|l| l.seq == seq)?;
            let actor = line.actor.as_deref()?;
            let target = crate::motion::Aim::action_target(line)?;
            let hit = line.shots.iter().find(|s| s.target == target)?.hit?;
            let crossing = if crate::animator::Crossing::applies(line) {
                let mark = |id: &str| {
                    let c = battle.combatants.iter().find(|c| c.id == id)?;
                    Some((
                        df_rig::Vec3::from_array(self.movers.get(id)?.at(now_ms)),
                        self.figure_height_m(c),
                    ))
                };
                crate::animator::Crossing::between(
                    mark(actor)?,
                    mark(target)?,
                    ((now_ms - at) * 0.001) as f32,
                )
            } else {
                None
            };
            Some((actor, target, hit, crossing))
        });
        let receiving = exchange.and_then(|(actor, target, hit, crossing)| {
            if !hit || crossing.is_some() || actor == target {
                return None;
            }
            let (seq, at) = self.exchange.contact()?;
            let cue = battle.feed.iter().find(|l| l.seq == seq)?.cue.as_ref()?;
            if cue.kind != crate::wire::CueKind::Melee {
                return None;
            }
            Some((
                target,
                self.movers.get(actor)?.at(now_ms),
                ((now_ms - at) * 0.001) as f32,
            ))
        });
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
            if model_art == Some("vex") && combatant.kind.starts_with("goblin") {
                for (channel, tint) in look.tint.iter_mut().zip([0.58, 1.06, 0.41]) {
                    *channel *= tint;
                }
            }
            if model_art == Some("lyra") && combatant.kind == "assassin" {
                for (channel, tint) in look.tint.iter_mut().zip([0.45, 0.47, 0.65]) {
                    *channel *= tint;
                }
            }
            if model_art == Some("maren") && combatant.kind == "barbed_devil" {
                for (channel, tint) in look.tint.iter_mut().zip([1.27, 0.44, 0.32]) {
                    *channel *= tint;
                }
            }
            // Keep the subject readable against deep baked shadows during the fall insert.
            if insert == Some(combatant.id.as_str()) && combatant.hit_points <= 0 {
                look.tint = look.tint.map(|c| c * 1.85);
            }
            look.fade *= self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
            let aim_target = mover.foe.as_deref().and_then(|id| {
                self.models
                    .anchors(id)
                    .map(|anchors| anchors.chest)
                    .or_else(|| {
                        // A procedural wolf and sprite stand-ins have no rigged chest.
                        let target = battle.combatants.iter().find(|c| c.id == id)?;
                        let mut at = self.movers.get(id)?.at(now_ms);
                        at[1] += self.figure_height_m(target) * 0.62;
                        Some(at)
                    })
            });
            // Exchange a glance after the celebration. Keep this out of combat
            // targeting so the props stay stowed and the feet keep their mark.
            let companion = (peaceful && combatant.hit_points > 0)
                .then(|| {
                    let from = mover.at(now_ms);
                    let (s, c) = mover.heading.sin_cos();
                    battle
                        .combatants
                        .iter()
                        .filter(|other| {
                            other.side == combatant.side
                                && other.id != combatant.id
                                && other.hit_points > 0
                        })
                        .filter_map(|other| {
                            let mut at = self.movers.get(&other.id)?.at(now_ms);
                            let (x, z) = (at[0] - from[0], at[2] - from[2]);
                            let d = x.hypot(z);
                            at[1] += self.figure_height_m(other) * 0.88;
                            (x * s + z * c > -0.2 * d).then_some((d, at))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, at)| at)
                })
                .flatten();
            let shown = self
                .told
                .iter()
                .find(|c| c.id == combatant.id)
                .unwrap_or(combatant);
            let controlled =
                self.rear.active && self.rear.actor.as_deref() == Some(combatant.id.as_str());
            let (base, heading, moving, travel) = if controlled {
                let active_move = self.rear.speed_m_s > 0.12;
                let settling =
                    !active_move && self.rear.stopped_ms.is_some_and(|at| now_ms - at < 280.0);
                let moving = active_move.then(|| Pace {
                    state: if self.rear.speed_m_s > 3.1 {
                        crate::models::AnimState::Run
                    } else {
                        crate::models::AnimState::Walk
                    },
                    step_ms: if self.rear.speed_m_s > 3.1 {
                        320.0
                    } else {
                        520.0
                    },
                    rate: 1.0,
                });
                let travel = (active_move || settling).then(|| crate::motion::Travel {
                    distance_m: self.rear.distance_m,
                    speed_m_s: self.rear.speed_m_s,
                    started_ms: self.rear.started_ms,
                    ended: !active_move,
                });
                (self.rear.position, self.rear.heading, moving, travel)
            } else {
                (
                    mover.at(now_ms),
                    mover.heading,
                    mover.pace.filter(|_| mover.walk.moving(now_ms)),
                    mover.walk.travel_frame(previous_ms, now_ms),
                )
            };
            modelled.push(ModelInput {
                vitals: (shown.hit_points, shown.maximum),
                introducing: self.intro.before_call(),
                portrait_visible: !self.intro.before_call()
                    || matches!(self.director.focus(), Focus::Combatant(id) if id == &combatant.id),
                contact: self.exchange.contact(),
                crossing: exchange
                    .filter(|(a, b, _, _)| *a == combatant.id || *b == combatant.id)
                    .and_then(|(_, target, _, pair)| {
                        Some(pair?[usize::from(target == combatant.id)])
                    }),
                incoming_blow: receiving
                    .filter(|(id, _, _)| *id == combatant.id)
                    .map(|(_, from, age)| (from, age)),
                attack_hit: exchange
                    .filter(|(a, _, _, _)| *a == combatant.id)
                    .map(|e| e.2),
                cast_release_ms: self.stage.charge_release(&combatant.id, now_ms),
                companion,
                id: &combatant.id,
                side: combatant.side,
                art: model_art,
                model_url,
                profile,
                base,
                heading,
                pose: pose_shown(&self.held_poses, combatant, now_ms),
                moving,
                travel,
                look,
                loadout: combatant
                    .visual
                    .as_ref()
                    .and_then(|visual| visual.loadout.as_ref()),
                aim_target,
                target_height: mover.foe.as_deref().and_then(|id| {
                    battle
                        .combatants
                        .iter()
                        .find(|other| other.id == id)
                        .map(|other| self.figure_height_m(other))
                }),
                watch_target: mover.watch_target,
                duck: flight
                    .filter(|(_, _, side, _)| *side == combatant.side)
                    .map_or(0., |(a, b, _, left)| {
                        crate::motion::duck_share(a, b, mover.at(now_ms), left)
                    }),
                // During the introduction the first close-up can arrive
                // before the fitted combat guard has loaded. Meet the party
                // in a relaxed stance, then ready gear on the initiative cut.
                peaceful: (peaceful || self.intro.before_call()) && !controlled,
            });
        }
        self.models.update(
            &self.gpu.device,
            &self.gpu.queue,
            &modelled,
            &battle.grid,
            now_ms,
            &mut self.scene_fx,
            (&mut self.review, self.acted_seq),
        );
        if let Some((seq, _)) = self.exchange.contact()
            && modelled
                .iter()
                .any(|f| f.duck > 0. && f.pose == Pose::Standing)
        {
            self.stage.clear_ally(seq);
        }
        self.stage.follow_poses(&self.models);
        for figure in &pictured {
            let Some(travel) = figure.travel else {
                continue;
            };
            let plant = self
                .models
                .planted(figure.id)
                .filter(|_| figure.pose == Pose::Standing);
            if let Some(plant) = plant {
                if self.review.enabled {
                    self.review.note(
                        self.acted_seq,
                        "plant",
                        format!(
                            "actor:{}/stage:{now_ms:.1}/right:{}/running:{}/at:{:.2}_{:.2}_{:.2}",
                            figure.id,
                            plant.right,
                            plant.running,
                            plant.at[0],
                            plant.at[1],
                            plant.at[2]
                        ),
                    );
                }
                self.stage.plant(figure, plant, now_ms);
            }
            if let Some(audio) = &mut self.audio {
                if let Some(plant) = plant {
                    audio.plant(figure.id, travel.started_ms, now_ms, plant);
                }
                if travel.ended || figure.pose != Pose::Standing {
                    audio.finish_steps(
                        figure.id,
                        travel.started_ms,
                        now_ms,
                        figure.pose == Pose::Standing,
                    );
                }
            }
        }
        if let Some((seq, at)) = self.exchange.contact()
            && (-380.0..310.).contains(&(now_ms - at))
            && let Some(line) = battle.feed.iter().find(|line| line.seq == seq)
            && line.shots.len() == 1
            && line
                .cue
                .as_ref()
                .is_some_and(|cue| cue.kind == crate::wire::CueKind::Melee && cue.attack.is_some())
            && let Some(actor) = line.actor.as_deref()
            && let Some(anchors) = self.models.weapon_anchors(actor)
        {
            let point = exchange.and_then(|(_, target, _, crossing)| {
                crossing?[0].contact(anchors, self.models.weapon_anchors(target)?)
            });
            if self.review.enabled {
                let mark = |[x, y, z]: [f32; 3]| format!("{x:.3}_{y:.3}_{z:.3}");
                let target = &line.shots[0].target;
                let body = self.models.anchors(target);
                let chest = body.map(|a| mark(a.chest));
                let head = body.map(|a| mark(a.head));
                let guard = self.models.weapon_anchors(target);
                let defence = guard.map(|a| mark(a.tip_world_pos));
                let guard_base = guard.map(|a| mark(a.blade_base_world_pos));
                let attacker = self.models.anchors(actor);
                let actor_chest = attacker.map(|a| mark(a.chest));
                let actor_head = attacker.map(|a| mark(a.head));
                let left = attacker.map(|a| mark(a.left_hand));
                let right = attacker.map(|a| mark(a.right_hand));
                self.review.note(seq, "melee_pose", format!(
                    "stage:{now_ms:.1}/delta:{:.1}/actor:{actor}/target:{target}/grip:{}/base:{}/\
                     tip:{}/chest:{}/parry:{}/head:{}/defence:{}/actor_chest:{}/guard_base:{}/\
                     actor_head:{}/left:{}/right:{}",
                    now_ms-at, mark(anchors.grip_world_pos), mark(anchors.blade_base_world_pos),
                    mark(anchors.tip_world_pos), chest.as_deref().unwrap_or("-"), point.is_some(),
                    head.as_deref().unwrap_or("-"), defence.as_deref().unwrap_or("-"),
                    actor_chest.as_deref().unwrap_or("-"), guard_base.as_deref().unwrap_or("-"),
                    actor_head.as_deref().unwrap_or("-"), left.as_deref().unwrap_or("-"),
                    right.as_deref().unwrap_or("-")
                ));
            }
            self.stage.pose_blow(seq, now_ms, point);
            self.stage.place_melee_contact(
                seq,
                now_ms,
                anchors.tip_world_pos,
                self.models
                    .anchors(&line.shots[0].target)
                    .map(|body| body.chest),
            );
        }
        self.stage.follow_contact(now_ms, |id| {
            if self.in_the_way.get(id).is_some_and(|fade| *fade <= 0.) {
                return None;
            }
            self.models
                .anchors(id)
                .map(|body| (body.chest, body.chest_rotation))
                .or_else(|| {
                    let (local, rotation) = self.wolf_falls.get(id)?.chest();
                    let mover = self.movers.get(id)?;
                    let (s, c) = mover.heading.sin_cos();
                    let scale =
                        height_m(battle.combatants.iter().find(|actor| actor.id == id)?.size)
                            / 1.75;
                    let p = mover.at(now_ms);
                    Some((
                        [
                            p[0] + scale * (c * local.x + s * local.z),
                            p[1] + scale * local.y,
                            p[2] + scale * (c * local.z - s * local.x),
                        ],
                        df_rig::Quat::from_axis_angle(df_rig::Vec3::UP, mover.heading) * rotation,
                    ))
                })
        });
        self.stage.pose_casts(now_ms, |id| {
            let body = self.models.anchors(id)?;
            let staff = battle
                .combatants
                .iter()
                .find(|actor| actor.id == id)
                .filter(|actor| staff_caster(actor))
                .is_some();
            let focus = self
                .models
                .weapon_anchors(id)
                .map_or(body.right_hand, |anchor| {
                    if staff {
                        return anchor.tip_world_pos;
                    }
                    // The hand bone is the wrist, not the grasp centre. Ignore
                    // stale or stowed sockets and props held by the other hand.
                    let gap = (0..3)
                        .map(|k| (anchor.grip_world_pos[k] - body.right_hand[k]).powi(2))
                        .sum::<f32>();
                    if gap < 0.18 * 0.18 {
                        anchor.grip_world_pos
                    } else {
                        body.right_hand
                    }
                });
            Some([focus, body.left_hand])
        });
        let strings = self.models.bowstrings();
        if self.review.enabled {
            for (id, s) in strings.iter().filter(|(_, s)| s.is_drawing) {
                if let Some(body) = self.models.anchors(id) {
                    let dist = |a: [f32; 3], b: [f32; 3]| {
                        (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
                    };
                    let middle = std::array::from_fn(|k| (s.top[k] + s.bottom[k]) * 0.5);
                    let hand = dist(s.nock, body.left_hand).max(dist(s.nock, body.right_hand));
                    self.review.note(
                        s.seq,
                        "draw_pose",
                        format!(
                            "actor:{id}/stage:{now_ms:.1}/span:{hand:.3}/pull:{:.3}/\
                             head:{:.3}/width:{:.3}",
                            dist(s.nock, middle),
                            dist(s.nock, body.head),
                            dist(s.top, s.bottom)
                        ),
                    );
                }
            }
        }
        let blade_swings = self.models.blade_swings();
        if self.in_the_way.is_empty() {
            self.stage.set_bowstrings(strings, self.models.slings());
            self.stage.set_blade_swings(blade_swings);
        } else {
            let visible = strings
                .iter()
                .filter(|(id, _)| !self.in_the_way.contains_key(*id))
                .map(|(id, s)| (id.clone(), *s))
                .collect();
            self.stage.set_bowstrings(&visible, self.models.slings());
            let visible_blades = blade_swings
                .iter()
                .filter(|((id, _), _)| !self.in_the_way.contains_key(id.as_str()))
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            self.stage.set_blade_swings(&visible_blades);
        }
        let log = self.models.take_log();
        if !log.is_empty() {
            self.stage.record(log, LogClock::Stage);
        }
        // A modelled figure's label stands over its own posed head, so it never reads as its
        // neighbour's nor sits on its head, and never far over its size's top: a model whose
        // crown reads too high would leave its plate and leader floating well over its head.
        for (id, anchor) in &mut anchors {
            if let Some(plate) = self.models.plate(id) {
                *anchor = modelled_label(plate, *anchor);
            }
            // A look over the head (stunned stars, a hunter's mark) sits between the head and the
            // plate, never over its text.
            if let Some(combatant) = self.told.iter().find(|shown| shown.id == *id)
                && !procedural_wolf(combatant)
            {
                anchor[1] +=
                    status::reach_over_head_m(&combatant.conditions, height_m(combatant.size));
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
        if self.rear.active {
            self.step_rear_control(now_ms);
            let lowest_eye_m = self.lowest_eye_m(None);
            self.update_rear_camera(now_ms, lowest_eye_m);
            self.fade_in_the_way(now_ms, aspect);
            return;
        }
        if self
            .pause_told
            .as_ref()
            .is_some_and(|told| told.winner.is_some())
        {
            self.director.finish_beat(now_ms);
        }
        if self.reinforcement_shot.as_ref().is_some_and(|shot| {
            now_ms >= shot.until_ms
                || self.director.focus() != &Focus::Follow
                || self.exchange.contact().is_some()
                || self.gallery.is_some()
        }) {
            self.reinforcement_shot = None;
        }
        let subject = self.camera_subject(now_ms);
        let mut goal = self.camera_goal(subject.as_ref(), now_ms, aspect, css);
        // A flight or a fall already eases along a timed arc. A second
        // full-length spring would lag behind contact.
        let travelling = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| take.contact_angle() || matches!(take.name, "pass" | "landing"));
        // The turn order is hidden on the landing. Track the rendered torso
        // as it moves away from the grid centre. Ease down only as it settles.
        if self.letterboxed
            && aspect >= 4. / 3.
            && let Some(plan) = &self.planned_shot
            && plan.take.is_some_and(|t| t.name == "landing")
            && let Focus::Combatant(id) = self.director.focus()
            && let Some(body) = self.models.anchors(id)
            && let Some(pose) = &mut goal
        {
            if let Some(partner) = plan.fall_partner.as_deref() {
                if let (Some(standing), Some(a), Some(b)) = (
                    self.models.anchors(partner),
                    self.movers.get(partner),
                    self.movers.get(id),
                ) {
                    self.camera.fov = pose.frame_landing(
                        [standing.head, body.head],
                        [a.at(now_ms), b.at(now_ms)],
                        self.models.weapon_anchors(partner).map(|p| p.tip_world_pos),
                        self.camera.fov,
                        aspect,
                    );
                }
            } else {
                let u = ((now_ms - plan.since_ms) / 430.).clamp(0., 1.) as f32;
                pose.centre_fall(body.chest, u * u * (3. - 2. * u));
            }
        }
        // A step inside long reach moves the posed body away from its
        // grid base. Include that displacement in the live two-shot.
        if let Some((_, Subject::TwoShot { actor, target })) = &subject
            && let Some(pose) = &mut goal
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some_and(|t| t.impact_strength() > 0.))
            && let Some((seq, at)) = self.exchange.contact()
            && let Some(line) = self
                .battle
                .as_ref()
                .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
            && line
                .cue
                .as_ref()
                .is_some_and(|c| c.kind == crate::wire::CueKind::Melee)
        {
            if self
                .planned_shot
                .as_ref()
                .and_then(|s| s.take)
                .is_some_and(|t| t.name == "parry")
            {
                pose.balance_parry(*actor, *target, (self.camera.fov, aspect));
            } else {
                let class = line
                    .cue
                    .as_ref()
                    .and_then(|c| c.attack.as_deref())
                    .and_then(crate::weapons::srd_weapon_spec)
                    .map(|s| s.class);
                let view = (self.camera.fov, aspect);
                let delta = ((now_ms - at) * 0.001) as f32;
                pose.balance_melee(
                    *actor,
                    *target,
                    view,
                    delta,
                    class,
                    self.planned_shot
                        .as_ref()
                        .is_some_and(|p| p.take.is_some_and(|t| t.name == "answer")),
                );
                if css.0 > 820. && css.1 > 500. {
                    pose.centre_hit(
                        *actor,
                        *target,
                        view,
                        delta,
                        class,
                        self.exchange.hit_pan(now_ms),
                    );
                }
            }
        }
        let mut arrival = if self.reinforcement_shot.is_some() || travelling {
            1.
        } else {
            0.
        };
        // Ease back from the tracking lens as the last stride brakes.
        // Show the surrounding lattice without cutting or slowing the turn.
        if let Some((id, Subject::Move { .. })) = &subject
            && let Some(mover) = self.movers.get(id)
            && let Some(pose) = &mut goal
        {
            let left = mover.walk.finished_ms() - now_ms;
            if let Some(plan) = self.planned_shot.as_ref()
                && let Some((fitted, destination)) = plan.arrival
            {
                let age_ramp = (((now_ms - plan.since_ms - 100.) / 300.) as f32).clamp(0., 1.);
                let smooth = age_ramp * age_ramp * (3. - 2. * age_ramp);
                let lift = follow::arrival_lift(left) * smooth;
                if lift > 0. {
                    let lens = follow::ARRIVAL_FOV;
                    let mut wide = follow::arrive(fitted, destination, left);
                    wide.distance_m = wide.distance_m.min(pose.distance_m * 1.45);
                    arrival = lift;
                    *pose = follow::Take::travel(*pose, wide, lift);
                    self.camera.fov += (lens - self.camera.fov) * lift;
                    self.camera.aperture += (3.2 - self.camera.aperture) * lift;
                }
            }
        }
        if let Some(panel) = &self.tilt_controls {
            let aperture = panel.aperture.value();
            if aperture > 0. {
                self.camera.aperture = aperture.max(1.);
            }
        }
        let lowest_eye_m = self.lowest_eye_m(subject.as_ref().map(|(_, subject)| subject));
        if let Some(mut pose) = self
            .director
            .step(goal, self.camera.pose(), now_ms, arrival)
        {
            // The missile is already interpolated on the stage clock. The
            // ordinary follow spring would trail behind it by several metres.
            if let Some((_, Subject::TwoShot { actor, target })) = &subject
                && let Some(plan) = &self.planned_shot
                && plan.take.is_some_and(|t| t.name == "pass")
                && let Some((seq, release)) = self.exchange.release()
                && let Some((_, impact)) = self.exchange.contact()
                && let Some(at) = self.stage.missile_at(seq, now_ms)
            {
                let t = ((now_ms - release) / (impact - release).max(1.)) as f32;
                pose = follow::Coverage::chase([*actor, *target], plan.start.yaw, at, t);
                self.camera.fov = 2. * (10.125_f32 / 52.).atan();
                if self
                    .tilt_controls
                    .as_ref()
                    .is_none_or(|p| p.aperture.value() <= 0.)
                {
                    self.camera.aperture = 2.8;
                }
            }
            if let Some(plan) = &self.planned_shot
                && let Some((entry, impact)) = plan.incoming
            {
                (pose, self.camera.fov) = follow::Coverage::receive_move(
                    pose,
                    entry,
                    self.camera.fov,
                    aspect,
                    now_ms - plan.since_ms,
                    impact - plan.since_ms,
                );
            }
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
        self.camera.set_lowest_eye(lowest_eye_m);
        self.fade_in_the_way(now_ms, aspect);
    }

    /// Eases each figure in the camera's way to `IN_THE_WAY_FADE` and every other back to whole,
    /// for the shot filmed at `now_ms` on a view `aspect` wide; the figures are drawn again while
    /// any fade moves. Only a followed shot fades anyone.
    fn fade_in_the_way(&mut self, now_ms: f64, aspect: f32) {
        self.in_the_way_ms = now_ms;
        let pose = self.camera.pose();
        let filmed: Vec<_> = if let Some(group) = &self.reinforcement_shot {
            self.battle
                .iter()
                .flat_map(|b| &b.combatants)
                .filter(|c| group.ids.contains(&c.id))
                .filter_map(|c| self.camera_figure(c, now_ms))
                .collect()
        } else {
            self.camera_shot
                .as_ref()
                .map(|shot| shot.subject.figures())
                .unwrap_or_default()
        };
        // The overview and the closing shot film every figure: none is in another's way.
        let casualty = matches!(self.director.current(now_ms), Focus::Combatant(_))
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some_and(|take| take.name == "landing"));
        // An insert is a single-subject edit. A neighbour just out of frame
        // may still put a blade or a bow across the face. Use the same shot
        // visibility for figures, bases, labels, strings and garments.
        let take = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .map(|take| take.name);
        let Some(battle) = self.battle.as_ref() else {
            return;
        };
        let blast = self
            .exchange
            .contact()
            .and_then(|(seq, _)| battle.feed.iter().find(|l| l.seq == seq)?.area.as_ref());
        let mut moving = false;
        for combatant in &battle.combatants {
            let Some(figure) = self.camera_obstacle(combatant, now_ms) else {
                continue;
            };
            let partner = casualty
                && self
                    .planned_shot
                    .as_ref()
                    .and_then(|s| s.fall_partner.as_deref())
                    == Some(combatant.id.as_str());
            let active_id = self.told_active.as_deref().or(battle.active.as_deref());
            let own = partner
                || (take == Some("pass") && blast.is_some_and(|a| a.intersects(combatant)))
                || active_id == Some(combatant.id.as_str())
                || self
                    .camera_shot
                    .as_ref()
                    .and_then(|shot| shot.key.split_once(TARGET_KEY))
                    .is_some_and(|(_, target)| target == combatant.id)
                || filmed
                    .iter()
                    .any(|shown| same_spot(shown.feet, figure.feet));
            // Keep normal-sized surrounding combatants and prior casualties solid across all
            // shots (including casualty inserts) so the battlefield never empties or stipples
            // mid-fight; only hide giant occluders (> 2 m) or fallen bodies on victory.
            let giant_blocks = !own
                && figure.height_m > 2.0
                && follow::blocks_subject(&figure, &filmed, &pose, (self.camera.fov, aspect));
            let isolate = giant_blocks
                || (take == Some("victory") && combatant.hit_points <= 0);
            let next = if isolate { IN_THE_WAY_FADE } else { 1.0 };
            let shown = self.in_the_way.get(&combatant.id).copied().unwrap_or(1.0);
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
        Self::drawn_height(&self.models, &self.stage, combatant)
    }

    fn drawn_height(models: &ModelStage, stage: &VfxStage, combatant: &CombatantView) -> f32 {
        if procedural_wolf(combatant) {
            return height_m(combatant.size) * 1.13 / 1.75;
        }
        let (model_art, model_url, _) = combatant_model_target(stage, combatant);
        models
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

    /// `combatant` as something the camera must not film through or put its lens in at `now_ms`:
    /// standing as `camera_figure` has it, or lying (`LYING_HEIGHT_M` high) where it fell.
    fn camera_obstacle(&self, combatant: &CombatantView, now_ms: f64) -> Option<follow::Figure> {
        self.camera_figure(combatant, now_ms).or_else(|| {
            Some(follow::Figure {
                feet: self.movers.get(&combatant.id)?.at(now_ms),
                height_m: LYING_HEIGHT_M,
            })
        })
    }

    /// The combatants at `now_ms` as an overview frames them: those standing, where each lying one
    /// lies, and the level way the standing face on average (`None` when they face every way).
    fn overview_figures(
        &self,
        now_ms: f64,
    ) -> (Vec<follow::Figure>, Vec<[f32; 3]>, Option<[f32; 2]>) {
        let mut standing = Vec::new();
        let mut fallen = Vec::new();
        let mut facing = [0.0_f32; 2];
        for combatant in self.battle.iter().flat_map(|battle| &battle.combatants) {
            let Some(mover) = self.movers.get(&combatant.id) else {
                continue;
            };
            match self.camera_figure(combatant, now_ms) {
                Some(figure) => {
                    let (sin, cos) = mover.heading.sin_cos();
                    facing = [facing[0] + sin, facing[1] + cos];
                    standing.push(figure);
                }
                None => fallen.push(mover.at(now_ms)),
            }
        }
        let length = facing[0].hypot(facing[1]);
        let facing = (length > 1e-3).then(|| facing.map(|value| value / length));
        (standing, fallen, facing)
    }

    /// Every combatant at `now_ms`, standing or lying (`camera_obstacle`).
    fn table_figures(&self, now_ms: f64) -> Vec<follow::Figure> {
        self.battle
            .iter()
            .flat_map(|battle| &battle.combatants)
            .filter_map(|combatant| self.camera_obstacle(combatant, now_ms))
            .collect()
    }

    /// The figures, standing or lying, `subject` does not film, at `now_ms`: the ones that may
    /// stand in its way or too near its eye.
    fn bystanders(&self, subject: &Subject, now_ms: f64) -> Vec<follow::Figure> {
        let filmed = subject.figures();
        self.battle
            .iter()
            .flat_map(|battle| &battle.combatants)
            .filter_map(|combatant| self.camera_obstacle(combatant, now_ms))
            .filter(|figure| {
                !filmed
                    .iter()
                    .any(|shown| same_spot(shown.feet, figure.feet))
            })
            .collect()
    }

    /// Eases the view cutaway toward what the camera films at `stage_ms`: a peephole before each
    /// standing combatant (`cut_holes`), whatever the shot. Each new shot is logged as
    /// `feel:view_cut`.
    fn follow_view_cut(&mut self, stage_ms: f64) {
        let elapsed_s = ((stage_ms - self.view_cut_ms) / 1000.0) as f32;
        self.view_cut_ms = stage_ms;
        let key = match self.director.current(stage_ms).clone() {
            Focus::Battle => "battle".to_owned(),
            Focus::Free => "free".to_owned(),
            _ if matches!(self.grid_hold(), Hold::Ended) => "ended".to_owned(),
            _ => self
                .camera_shot
                .as_ref()
                .map_or_else(|| "table".to_owned(), |shot| shot.key.clone()),
        };
        let holes = self.cut_holes(stage_ms);
        if self.previous_view.is_none() {
            self.view_cut.snap(&holes);
        }
        let goal = Some((key, holes));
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

    /// The view cut's peepholes at `now_ms` by combatant id, one before each standing combatant,
    /// most wanted first and `view_cut::MAX_HOLES` at most: the acting one, the shot's target, then
    /// the rest nearest the eye first.
    fn cut_holes(&self, now_ms: f64) -> Vec<(String, CutHole)> {
        let Some(battle) = self.battle.as_ref() else {
            return Vec::new();
        };
        let eye = self.camera.pose().eye();
        let target = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.split_once(TARGET_KEY))
            .map(|(_, id)| id);
        let mut standing: Vec<(u8, f32, &str, follow::Figure)> = battle
            .combatants
            .iter()
            .filter_map(|combatant| {
                let id = combatant.id.as_str();
                let selected =
                    matches!(self.director.focus(), Focus::Combatant(focus) if focus == id)
                        || self.reinforcement_shot.as_ref()
                            .is_some_and(|shot| shot.ids.contains(&combatant.id));
                let figure = if selected || target == Some(id) {
                    self.camera_obstacle(combatant, now_ms)?
                } else {
                    self.camera_figure(combatant, now_ms)?
                };
                let rank = if selected || battle.active.as_deref() == Some(id) {
                    0
                } else if target == Some(id) {
                    1
                } else {
                    2
                };
                let apart: [f32; 3] = std::array::from_fn(|axis| figure.feet[axis] - eye[axis]);
                let distance_m = apart.iter().map(|axis| axis * axis).sum::<f32>().sqrt();
                Some((rank, distance_m, id, figure))
            })
            .collect();
        standing.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut holes: Vec<_> = standing
            .into_iter()
            .take(view_cut::MAX_HOLES)
            .map(|(_, _, id, figure)| {
                let mut hole = CutHole::before(&figure);
                if !matches!(self.director.focus(), Focus::Free) {
                    // Carry the near cut down to the feet and base ring. Retain actual
                    // floor discs, including under the wider silhouette of a fall.
                    hole.centre[1] -= figure.height_m * 0.10;
                    hole.radius_m = (hole.radius_m + 0.20).max(1.35);
                    hole.floor_y_m = figure.feet[1] + 0.10;
                    if figure.height_m <= LYING_HEIGHT_M {
                        // The final hit can hold for a few frames before the edit.
                        // Keep the existing cone through that interval instead of
                        // moving its focal point under the floor.
                        if let Some(f) =
                            self.camera_shot
                                .as_ref()
                                .and_then(|shot| match shot.subject {
                                    Subject::TwoShot { target: f, .. } if target == Some(id) => {
                                        Some(f)
                                    }
                                    _ => None,
                                })
                        {
                            hole.centre = f.middle();
                            hole.centre[1] -= f.height_m * 0.10;
                            hole.radius_m = (CutHole::before(&f).radius_m + 0.20).max(1.35);
                        } else {
                            hole.centre[1] = figure.feet[1] + 0.40;
                            hole.radius_m = 1.62;
                        }
                    }
                }
                (id.to_owned(), hole)
            })
            .collect();
        if self.reinforcement_shot.is_some()
            && let Some(plan) = &self.planned_shot
            && let Some(shot) = &self.camera_shot
            && let Some(hole) = CutHole::overhead(
                eye,
                self.camera.pose().target,
                shot.subject.actor().feet[1],
                self.camera.fov,
                plan.aspect,
            )
        {
            holes.insert(0, ("reinforcements/overhead".to_owned(), hole));
            holes.truncate(view_cut::MAX_HOLES);
        }
        // The edges of an insert can pick up an isolated splat behind a
        // nearer rock. Limit clearance to the air in front of the subject.
        if let Some(plan) = &self.planned_shot
            && let Some(take) = plan.take
            && matches!(take.name, "draw" | "receive" | "landing")
            && let Some(shot) = &self.camera_shot
        {
            let floor = match &shot.subject {
                Subject::TwoShot { target, .. } if take.name == "receive" => target.feet[1],
                _ => shot.subject.actor().feet[1],
            };
            if let Some(hole) = CutHole::foreground(
                eye,
                self.camera.pose().target,
                floor,
                self.camera.fov,
                plan.aspect,
            ) {
                holes.insert(0, ("insert/foreground".to_owned(), hole));
                holes.truncate(view_cut::MAX_HOLES);
            }
        }
        // During the crane the scanned tree canopy can lie between
        // individual character cones. Clear the air over the board too.
        if let Some(plan) = &self.planned_shot
            && plan.arrival.is_some()
            && let Some(Subject::Move { walker, .. }) =
                self.camera_shot.as_ref().map(|s| &s.subject)
            && let Some(hole) = CutHole::overhead(
                eye,
                self.camera.pose().target,
                walker.feet[1],
                self.camera.fov,
                plan.aspect,
            )
        {
            holes.insert(holes.len().min(1), ("move/overhead".to_owned(), hole));
            holes.truncate(view_cut::MAX_HOLES);
        }
        if self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| take.name == "pass")
            && let Some(Subject::TwoShot { actor, target }) =
                self.camera_shot.as_ref().map(|shot| &shot.subject)
        {
            let corridor = CutHole::crossing(*actor, *target);
            let slot = holes.len().min(2);
            holes.splice(
                slot..slot,
                corridor
                    .into_iter()
                    .enumerate()
                    .map(|(i, hole)| (format!("flight/{i}"), hole)),
            );
            if let Some(hole) = CutHole::foreground(
                eye,
                self.camera.pose().target,
                actor.feet[1].max(target.feet[1]),
                self.camera.fov,
                self.planned_shot.as_ref().map_or(1., |shot| shot.aspect),
            ) {
                holes.insert(slot, ("flight/foreground".to_owned(), hole));
            }
            holes.truncate(view_cut::MAX_HOLES);
        }
        holes
    }

    /// The lowest the camera's eye may be, by the eye's clearance: over the highest floor within
    /// `LOCAL_FLOOR_M` of what `subject` films (its figures' feet among them), so a stair across
    /// the room never tips the camera into a plunge; with no subject (Home, a free camera) over
    /// the highest floor anywhere. The follow keeps its eye out of solid squares itself
    /// (`follow::Scenery::covers`). The roof cutaway (a development option) does not raise it:
    /// the view cut clears the eye's way.
    fn lowest_eye_m(&self, subject: Option<&Subject>) -> f32 {
        let Some(battle) = self.battle.as_ref() else {
            return f32::NEG_INFINITY;
        };
        let grid = &battle.grid;
        let Some(subject) = subject else {
            let floors = grid.heights.iter().flatten();
            return floors.fold(grid.origin_m[1], |high, floor| high.max(*floor)) + EYE_CLEARANCE_M;
        };
        let mut filmed: Vec<[f32; 3]> =
            subject.figures().iter().map(|figure| figure.feet).collect();
        match *subject {
            Subject::Move { ahead, .. } => filmed.push(ahead),
            Subject::Area { centre, .. } => filmed.push(centre),
            Subject::Idle(_) | Subject::TwoShot { .. } => {}
        }
        let near = |col: u16, row: u16| {
            let x = grid.origin_m[0] + (f32::from(col) + 0.5) * grid.square_m;
            let z = grid.origin_m[2] + (f32::from(row) + 0.5) * grid.square_m;
            filmed
                .iter()
                .any(|feet| (feet[0] - x).hypot(feet[2] - z) <= LOCAL_FLOOR_M)
        };
        let local = (0..grid.rows)
            .flat_map(|row| (0..grid.cols).map(move |col| (col, row)))
            .filter(|&(col, row)| near(col, row))
            .filter_map(|(col, row)| grid.height_m(col, row))
            .fold(f32::NEG_INFINITY, f32::max);
        filmed.iter().fold(local, |high, feet| high.max(feet[1])) + EYE_CLEARANCE_M
    }

    /// The pose the camera should glide to at `now_ms` for `subject` (the follow's or a held
    /// combatant's); the whole battle on Home; `None` leaves it where it is. Each shot is planned
    /// once ([`PlannedShot`]) from the last plan's turn, and held while it lasts: a walker's goal
    /// moves with it, its turn, tilt and distance kept; an overview is planned again only when a
    /// figure falls or rises, or the view's shape changes.
    fn camera_goal(
        &mut self,
        subject: Option<&(String, Subject)>,
        now_ms: f64,
        aspect: f32,
        css: (f32, f32),
    ) -> Option<follow::Pose> {
        let focus = self.director.current(now_ms).clone();
        let key = match (&focus, subject) {
            (Focus::Free, _) => {
                self.planned_shot = None;
                return None;
            }
            (Focus::Battle, _) => "battle",
            (_, Some((key, _))) => key.as_str(),
            (_, None) => return None,
        };
        let overview = key == "battle" || key.starts_with(SURVIVORS_KEY);
        let figures = if overview {
            let (standing, fallen, _) = self.overview_figures(now_ms);
            (standing.len(), fallen.len())
        } else {
            (0, 0)
        };
        // A walker's goal moves with it; an overview's stays.
        let mut feet = subject
            .filter(|_| !overview && self.reinforcement_shot.is_none())
            .map_or([0.0; 3], |(_, subject)| subject.actor().feet);
        let glide = self.director.settings().glide_s;
        let kind = subject.map_or("wide", |(_, subject)| subject.key());
        // A second attack against the same target is a fresh setup. Damage and
        // reaction lines stay in the same shot as the attack they resolve.
        let action = self
            .exchange
            .contact()
            .filter(|_| focus == Focus::Follow && matches!(kind, "two_shot" | "area"));
        let seed = if matches!(focus, Focus::Combatant(_)) || kind == "move" {
            // A held close-up spans the change of initiative without a second cut.
            0
        } else {
            action.map_or(self.turn_started_seq, |(seq, _)| seq)
        };
        let flight = action.and_then(|(seq, impact)| {
            let (_, release) = self.exchange.release().filter(|(s, _)| *s == seq)?;
            let (_, Subject::TwoShot { actor, target }) = subject? else {
                return None;
            };
            let crossing = (actor.feet[0] - target.feet[0]).hypot(actor.feet[2] - target.feet[2]);
            if crossing < 2.2 {
                return None;
            }
            let magic = self
                .battle
                .as_ref()
                .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
                .and_then(|l| l.cue.as_ref())
                .is_some_and(|c| c.spell.is_some());
            let track = !magic && aspect >= 1.2 && impact - release >= 860. && crossing >= 11.;
            let mut angle = if track && now_ms >= release {
                if now_ms < impact - follow::Coverage::reverse_lead(release, impact) {
                    follow::Coverage::Pass
                } else {
                    follow::Coverage::Receive
                }
            } else {
                follow::Coverage::projectile(release, impact, now_ms, magic, aspect)
            };
            if magic && aspect >= 1.2 && impact - release < 1. {
                angle = if now_ms < release - 55. {
                    follow::Coverage::Draw
                } else {
                    follow::Coverage::Pass
                };
            }
            if angle == follow::Coverage::Receive
                && self.planned_shot.as_ref().is_some_and(|plan| {
                    plan.take.is_some_and(|t| t.name == "draw")
                        && plan.contact_ms == Some(release)
                        && now_ms < plan.since_ms + 690.
                })
            {
                angle = follow::Coverage::Draw;
            }
            if angle == follow::Coverage::Draw
                && !magic
                && self
                    .battle
                    .as_ref()
                    .and_then(|b| b.feed.iter().find(|l| l.seq == seq))
                    .and_then(|l| l.cue.as_ref()?.attack.as_deref())
                    .and_then(crate::weapons::srd_weapon_spec)
                    .is_some_and(|spec| spec.class == df_rig::WeaponClass::Bow)
            {
                // Derive the angle from the acting turn, so rebuilding the
                // camera or seeking to this beat never changes the cut.
                let previous = self.battle.as_ref().map_or(0, |battle| {
                    battle
                        .feed
                        .iter()
                        .filter(|line| {
                            line.seq > self.turn_started_seq
                                && line.seq < seq
                                && line.kind == ATTACK_EVENT
                                && line.actor == battle.active
                                && line
                                    .cue
                                    .as_ref()
                                    .and_then(|c| c.attack.as_deref())
                                    .and_then(crate::weapons::srd_weapon_spec)
                                    .is_some_and(|s| s.class == df_rig::WeaponClass::Bow)
                        })
                        .count()
                });
                angle = if previous % 2 == 1 {
                    follow::Coverage::BowReturn
                } else {
                    follow::Coverage::Bow
                };
            }
            feet = angle.figure(*actor, *target).feet;
            Some((angle, release))
        });
        let card = if (self.director.introducing()
            || (self.cast_review && !self.director.filming_fall()))
            && let Focus::Combatant(id) = &focus
        {
            self.battle
                .as_ref()
                .and_then(|b| b.combatants.iter().enumerate().find(|(_, c)| c.id == *id))
                .map(|(index, actor)| {
                    let mut shot = if self.cast_review {
                        follow::Take::cast_portrait(index)
                    } else if self.intro.before_call() {
                        follow::Take::introduction(index)
                    } else {
                        follow::Take::first_actor(index)
                    };
                    // Look into the shield face instead of down its edge.
                    if actor
                        .visual
                        .as_ref()
                        .and_then(|v| v.loadout.as_ref())
                        .and_then(|l| l.off_hand.as_deref())
                        == Some("shield")
                    {
                        shot.turn = 0.16;
                    }
                    shot
                })
        } else {
            None
        };
        let setup = card.map_or_else(
            || flight.map_or("pair", |(angle, _)| angle.take().name),
            |take| take.name,
        );
        // Let the cheer play in close-up, then return to the result on
        // the battlefield. This is still Follow, so manual control wins.
        let tableau = key.starts_with(SURVIVORS_KEY)
            && self.planned_shot.as_ref().is_some_and(|plan| {
                plan.take.is_some_and(|take| {
                    take.name == "tableau"
                        || (take.name == "victory" && now_ms >= plan.since_ms + 6300.)
                })
            });
        let setup = if self.reinforcement_shot.is_some() {
            "reinforcements"
        } else if tableau {
            "tableau"
        } else {
            setup
        };
        let key = format!("{}/{kind}/{key}/{seed}/{setup}", focus.key());
        if let Some(planned) = self.planned_shot.as_ref().filter(|planned| {
            planned.key == key
                && (planned.aspect - aspect).abs() < 1e-3
                && planned.figures == figures
                && planned.arrival.is_none_or(|(_, end)| {
                    subject.is_some_and(|(id, _)| {
                        self.movers
                            .get(id)
                            .is_some_and(|m| m.walk.destination() == end)
                    })
                })
        }) {
            return Some(planned.sample(&mut self.camera, feet, now_ms, glide));
        }
        let yaw_from = self
            .planned_shot
            .as_ref()
            .map_or_else(|| self.camera.pose().yaw, |planned| planned.pose.yaw);
        let mut lens_from = [self.camera.fov, self.camera.aperture];
        let victory = key.contains(SURVIVORS_KEY);
        let landing = matches!(
            &focus,
            Focus::Combatant(id) if self.battle.as_ref().is_some_and(|battle| {
                battle.combatants.iter().any(|c| c.id == *id && c.hit_points <= 0)
            })
        );
        // Continue a lethal reaction in the same shot if we are already
        // looking at this defender. An unrelated death gets its own insert.
        let follow_fall = landing
            && self.planned_shot.as_ref().is_some_and(|p| {
                p.take.is_some_and(|t| t.name == "receive")
                    && matches!(&focus, Focus::Combatant(id) if p.key.split_once(TARGET_KEY)
                    .and_then(|(_,tail)| tail.split('/').next()) == Some(id.as_str()))
            });
        let mut arrival = None;
        let mut fall_partner = None;
        let mut wide_launch = false;
        let mut receive = None;
        let (take, start, pose) = if let Some(group) = &self.reinforcement_shot {
            let mut routes = Vec::new();
            let mut others = Vec::new();
            for actor in &self.battle.as_ref()?.combatants {
                let Some(figure) = self.camera_obstacle(actor, now_ms) else {
                    continue;
                };
                if group.ids.contains(&actor.id) {
                    let walk = &self.movers.get(&actor.id)?.walk;
                    let start = follow::Figure {
                        feet: *walk.route().first()?,
                        ..figure
                    };
                    routes.push((
                        start,
                        follow::Figure {
                            feet: walk.destination(),
                            ..figure
                        },
                    ));
                } else {
                    others.push(figure);
                }
            }
            let room = self.camera_room(css, None);
            let (start, pose) = follow::reinforcements(&routes, &others, yaw_from, aspect, &room)?;
            (Some(follow::Take::reinforcements()), start, pose)
        } else if let Some(take) = card {
            let (id, subject) = subject?;
            let room = self.camera_room(css, Some(subject));
            let facing = self.movers.get(id).map_or(yaw_from, |m| m.heading);
            let pose =
                follow::portrait(&[subject.actor()], facing, take, (take.fov, aspect), &room)?;
            let start = follow::Pose {
                distance_m: pose.distance_m * 1.07,
                yaw: pose.yaw + take.turn * 0.20,
                ..pose
            };
            (Some(take), start, pose)
        } else if focus == Focus::Follow && !overview {
            let (subject_key, subject) = subject?;
            let mut room = self.camera_room(css, Some(subject));
            let top_pad = if matches!(subject, Subject::TwoShot { .. }) {
                0.165
            } else {
                0.125
            };
            room.frame.top = room.frame.top.max(top_pad);
            room.frame.bottom = room.frame.bottom.min(0.90);
            let others = self.bystanders(subject, now_ms);
            if let (Some((angle, _)), Subject::TwoShot { actor, target }) = (flight, subject) {
                let quadruped = subject_key.split_once(TARGET_KEY).is_some_and(|(_, id)| {
                    self.battle.as_ref().is_some_and(|battle| {
                        battle
                            .combatants
                            .iter()
                            .any(|c| c.id == id && procedural_wolf(c))
                    })
                });
                let group: Vec<_> = self
                    .battle
                    .as_ref()
                    .and_then(|battle| {
                        let area = battle.feed.iter().find(|l| l.seq == seed)?.area.as_ref()?;
                        Some(
                            battle
                                .combatants
                                .iter()
                                .filter(|c| {
                                    battle.active.as_deref() != Some(c.id.as_str())
                                        && area.intersects(c)
                                })
                                .filter_map(|c| self.camera_obstacle(c, now_ms))
                                .collect(),
                        )
                    })
                    .unwrap_or_default();
                wide_launch = angle == follow::Coverage::Draw && group.len() >= 4 && aspect >= 1.2;
                // Keep the oblique staff broadside to the lens. Looking
                // along it projects its illuminated head over the face.
                // The following pass inherits this screen direction.
                let staff = self.battle.as_ref().is_some_and(|battle| {
                    battle
                        .combatants
                        .iter()
                        .any(|c| battle.active.as_ref() == Some(&c.id) && staff_caster(c))
                });
                let yaw_from = if staff && angle == follow::Coverage::Draw {
                    let axis = (target.feet[0] - actor.feet[0])
                        .atan2(target.feet[2] - actor.feet[2]);
                    let a = axis - std::f32::consts::FRAC_PI_3;
                    let b = axis + std::f32::consts::FRAC_PI_3;
                    if (a - yaw_from).sin().atan2((a - yaw_from).cos()).abs()
                        <= (b - yaw_from).sin().atan2((b - yaw_from).cos()).abs()
                    {
                        a
                    } else {
                        b
                    }
                } else {
                    yaw_from
                };
                let staff_focus = staff
                    .then(|| {
                        self.models
                            .weapon_anchors(self.battle.as_ref()?.active.as_deref()?)
                    })
                    .flatten()
                    .map(|a| a.tip_world_pos);
                let (start, pose) = if angle == follow::Coverage::Pass
                    && (group.len() > 1 || staff_focus.is_some())
                {
                    follow::Coverage::burst(
                        [*actor, *target],
                        &group,
                        yaw_from,
                        aspect,
                        &room,
                        staff_focus,
                    )
                } else {
                    angle.compose(
                        [*actor, *target],
                        &others,
                        yaw_from,
                        aspect,
                        &room,
                        follow::Receiver {
                            quadruped,
                            heading: subject_key
                                .split_once(TARGET_KEY)
                                .and_then(|(_, id)| self.movers.get(id))
                                .map(|m| m.heading),
                        },
                    )
                };
                if angle == follow::Coverage::Pass
                    && action.is_some_and(|(seq, _)| self.stage.missile_at(seq, now_ms).is_some())
                {
                    let receiver = follow::Receiver {
                        quadruped,
                        heading: subject_key
                            .split_once(TARGET_KEY)
                            .and_then(|(_, id)| self.movers.get(id))
                            .map(|m| m.heading),
                    };
                    let (framing, _) = follow::Coverage::Receive.compose(
                        [*actor, *target],
                        &others,
                        pose.yaw,
                        aspect,
                        &room,
                        receiver,
                    );
                    receive = Some(framing);
                }
                (Some(angle.take()), start, pose)
            } else {
                let previous = self.planned_shot.as_ref();
                let outgoing = previous.and_then(|shot| shot.take).map(|t| t.name);
                let from_fall = outgoing == Some("landing")
                    && matches!(subject, Subject::Idle(_) | Subject::Move { .. });
                let mut take = if from_fall {
                    follow::Take::return_to_play()
                } else {
                    follow::Take::for_subject(subject, seed)
                };
                if let Subject::TwoShot { actor, target } = subject
                    && action.is_some()
                {
                    let line = self
                        .battle
                        .as_ref()
                        .and_then(|b| b.feed.iter().find(|l| l.seq == seed));
                    let critical = line.is_some_and(|l| l.shots.iter().any(|s| s.critical));
                    let last = self.planned_shot.as_ref().and_then(|p| p.take);
                    let weapon = line
                        .and_then(|l| l.cue.as_ref())
                        .filter(|cue| cue.kind == crate::wire::CueKind::Melee)
                        .and_then(|cue| cue.attack.as_deref())
                        .and_then(crate::weapons::srd_weapon_spec)
                        .map(|s| s.class);
                    take = if line.is_some_and(crate::animator::Crossing::applies) {
                        follow::Take::parry()
                    } else if !critical
                        && weapon == Some(df_rig::WeaponClass::Polearm)
                        && target.height_m > 1.4 * actor.height_m
                    {
                        follow::Take::unequal(last)
                    } else if !critical
                        && (weapon == Some(df_rig::WeaponClass::Dagger)
                            || (weapon == Some(df_rig::WeaponClass::OneHandedHafted)
                                && (target.height_m / actor.height_m.max(0.1)) < 1.33
                                && (target.feet[0] - actor.feet[0])
                                    .hypot(target.feet[2] - actor.feet[2])
                                    < 2.4))
                    {
                        follow::Take::close_exchange(last)
                    } else if !critical
                        && matches!(
                            weapon,
                            Some(
                                df_rig::WeaponClass::TwoHandedHafted
                                    | df_rig::WeaponClass::TwoHandedBlade
                            )
                        )
                    {
                        let reply = self.battle.as_ref().is_some_and(|battle| {
                            battle.feed.iter().any(|line| {
                                line.seq > self.turn_started_seq
                                    && line.seq < seed
                                    && line.kind == ATTACK_EVENT
                                    && line.actor == battle.active
                            })
                        });
                        take.heavy_exchange(reply)
                    } else {
                        take.melee(critical, last)
                    };
                }
                // Compose against all bystanders (including large creatures) so foreground
                // figures never photobomb melee exchanges or close-ups.
                let visible = &others[..];
                let yaw_from = if let Subject::TwoShot { actor, target } = subject
                    && let Some(plan) = previous
                    && let Some(partner) = plan.fall_partner.as_deref()
                    && subject_key
                        .split_once(TARGET_KEY)
                        .is_some_and(|(id, _)| id == partner)
                    && let Some(last) = &self.camera_shot
                {
                    plan.pose
                        .next_exchange_yaw(*actor, last.subject.actor(), *target)
                } else {
                    yaw_from
                };
                let pose = follow::compose_take(
                    subject,
                    visible,
                    yaw_from,
                    (take.fov, aspect),
                    &room,
                    Some(take),
                );
                if let Subject::Move { walker, .. } = subject
                    && let Some(board) = &self.battle
                    && let Some(actor) = board.combatants.iter().find(|a| a.id == *subject_key)
                    && let Some(mover) = self.movers.get(subject_key)
                {
                    let last = mover.walk.destination();
                    let square = board.grid.square_m;
                    let footprint = f32::from(actor.size.squares());
                    let mut threats: Vec<_> = board
                        .combatants
                        .iter()
                        .filter(|a| a.side != actor.side)
                        .filter_map(|a| self.camera_figure(a, now_ms))
                        .filter_map(|f| {
                            let d = (f.feet[0] - last[0]).hypot(f.feet[2] - last[2]);
                            (d < (4.25 + 0.5 * footprint) * square).then_some((d, f))
                        })
                        .collect();
                    threats.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let nearby: Vec<_> = threats.iter().take(3).map(|(_, f)| *f).collect();
                    let shot = follow::Arrival {
                        path: mover.walk.route(),
                        walker: *walker,
                        square,
                        footprint,
                        nearby: &nearby,
                    };
                    arrival = Some((
                        shot.compose(pose, (follow::ARRIVAL_FOV, aspect), &room),
                        last,
                    ));
                }
                // Movement often arrives only a few frames after initiative.
                // Pick up the crane at its actual height without another cut.
                let continuing = outgoing == Some("return")
                    && matches!(subject, Subject::Move { .. })
                    && previous.is_some_and(|plan| {
                        now_ms - plan.since_ms < 1620.
                            && plan.key.split('/').nth(2) == Some(subject_key.as_str())
                    });
                let start = if continuing && !follow::Take::requires_cut(self.camera.pose(), pose) {
                    self.camera.pose()
                } else {
                    take.entrance(pose, subject, visible, aspect, &room)
                };
                (Some(take), start, pose)
            }
        } else if tableau {
            let mut wide = follow::Take::insert(true);
            wide.name = "tableau";
            wide.fov = FIELD_OF_VIEW;
            wide.aperture = 6.3;
            // The cast has just turned toward each other. Stay on their
            // front side for the final wide instead of looking past rubble
            // at the backs of their heads.
            let (standing, fallen, facing) = self.overview_figures(now_ms);
            let mut room = self.camera_room(css, None);
            room.frame.top = room.frame.top.max(0.18);
            let shot = follow::Overview {
                standing: &standing,
                fallen: &fallen,
                footprint: &[],
                facing,
                pitch: follow::OVERVIEW_PITCH,
                highest_pitch: follow::HIGHEST_PITCH,
            };
            let mut pose = follow::overview(&shot, yaw_from, (wide.fov, aspect), &room)?;
            // Allow for the full-height result banner above the back rank.
            pose.distance_m *= 1.025;
            (Some(wide), pose, pose)
        } else {
            let mut insert = (victory || landing).then(|| follow::Take::insert(victory));
            let paired = if landing
                && !follow_fall
                && self.letterboxed
                && self.director.filming_fall()
                && !self.dev_panels
                && self
                    .planned_shot
                    .as_ref()
                    .and_then(|s| s.take)
                    .is_some_and(|t| t.impact_strength() > 0.)
                && let Focus::Combatant(id) = &focus
                && let Some(previous) = self.camera_shot.as_ref()
                && let Some((partner, target_id)) = previous
                    .key
                    .strip_prefix("two_shot/actor:")
                    .and_then(|pair| pair.split_once(TARGET_KEY))
                && target_id == id
                && let Subject::TwoShot { actor, target } = &previous.subject
                && let Some(anchors) = self.models.anchors(id)
            {
                let lens = follow::Take::paired_landing();
                follow::paired_fall(
                    [*actor, *target],
                    self.camera.pose(),
                    anchors.head,
                    anchors.chest,
                    (lens.fov, aspect),
                    &self.camera_room(css, None),
                )
                .inspect(|_| {
                    insert = Some(lens);
                    fall_partner = Some(partner.to_owned());
                })
            } else {
                None
            };
            let view = (insert.map_or(FIELD_OF_VIEW, |t| t.fov), aspect);
            let pose = paired
                .or_else(|| self.plan_camera_goal(&focus, subject, yaw_from, now_ms, view, css))?;
            let start = if follow_fall {
                self.camera.pose()
            } else {
                pose
            };
            (insert, start, pose)
        };
        // The reverse angle begins in flight and pushes through the reaction,
        // instead of completing its move before the first frame of the cut.
        let contact_ms = match flight {
            Some((
                follow::Coverage::Draw | follow::Coverage::Bow | follow::Coverage::BowReturn,
                release,
            )) => Some(release),
            Some((follow::Coverage::Receive, _)) => None,
            Some((follow::Coverage::Pass, _)) | None => action.map(|(_, at)| at),
        };
        // Cut only at the start of a setup. World dice retain their original
        // landing locations across the edit and the HUD carries the result.
        // A fresh attack can already have dice in flight on the first
        // frame after a fall. Do not glide past the previous casualty
        // while the caption names someone else.
        let new_pair = matches!(subject, Some((_, Subject::TwoShot { .. })))
            && action.is_some()
            && self.planned_shot.as_ref().is_some_and(|old| {
                old.take.is_some_and(|t| t.name == "landing")
                    || old.key.split_once(TARGET_KEY).is_some_and(|(_, old)| {
                        key.split_once(TARGET_KEY)
                            .is_some_and(|(_, new)| old.split('/').next() != new.split('/').next())
                    })
            });
        let wave_cut = self.reinforcement_shot.is_some()
            || self
                .planned_shot
                .as_ref()
                .and_then(|p| p.take)
                .is_some_and(|t| t.name == "reinforcements");
        let idle_flash = take
            .is_some_and(|t| matches!(t.name, "establish" | "portrait"))
            && self
                .planned_shot
                .as_ref()
                .is_some_and(|old| now_ms - old.since_ms < 550.);
        if idle_flash
            && !wave_cut
            && !new_pair
            && card.is_none()
            && flight.is_none()
            && !victory
            && !landing
            && let Some(old) = &self.planned_shot
        {
            return Some(old.sample(&mut self.camera, old.feet, now_ms, glide));
        }
        if let Some(setup) = take
            && !follow_fall
            && self.planned_shot.is_some()
            && (wave_cut
                || new_pair
                || card.is_some()
                || matches!(
                    setup.name,
                    "low" | "cross_crit" | "ots_crit" | "profile_crit" | "return"
                )
                || flight.is_some()
                || victory
                || landing
                || follow::Take::requires_cut(self.camera.pose(), start))
        {
            self.director.cut(now_ms);
            self.previous_view = None;
            self.focus_band = None;
            let phase = setup.shot_phase(0., contact_ms.map(|at| now_ms - at));
            lens_from = [setup.opening_fov(phase), setup.iris(phase)];
            self.camera.fov = lens_from[0];
            self.camera.aperture = lens_from[1];
            let incoming = follow::Take::travel(start, pose, phase);
            self.camera.set_pose(setup.drift(incoming, 0.));
        }
        let incoming = if take.is_some_and(|t| t.name == "receive")
            && aspect >= 1.2
            && let Some((seq, release)) = self.exchange.release()
            && let Some((_, at)) = self.exchange.contact()
            && at - release >= 480.
        {
            self.stage.missile_at(seq, now_ms).map(|entry| (entry, at))
        } else {
            None
        };
        let planned = PlannedShot {
            fall_partner,
            incoming,
            receive,
            wide_launch,
            arrival,
            key,
            aspect,
            figures,
            feet,
            pose,
            take,
            start,
            since_ms: now_ms,
            contact_ms,
            lens_from,
        };
        let goal = planned.sample(&mut self.camera, feet, now_ms, glide);
        self.planned_shot = Some(planned);
        Some(goal)
    }

    /// The pose [`camera_goal`](Self::camera_goal) plans for `focus` and `subject` from the turn
    /// `yaw_from`. The battle's closing shot of its winners (`SURVIVORS_KEY`) is framed as Home's
    /// overview is, over the standing cast from lower down
    /// (`follow::VICTORY_PITCH`).
    fn plan_camera_goal(
        &self,
        focus: &Focus,
        subject: Option<&(String, Subject)>,
        yaw_from: f32,
        now_ms: f64,
        view: (f32, f32),
        css: (f32, f32),
    ) -> Option<follow::Pose> {
        match focus {
            Focus::Free => None,
            Focus::Battle => {
                // The combatants alone, as the closing shot frames them: never the level's
                // empty corners, which would take the eye out past the walls and the roof.
                let room = self.camera_room(css, None);
                let (standing, fallen, _) = self.overview_figures(now_ms);
                let shot = follow::Overview {
                    standing: &standing,
                    fallen: &fallen,
                    footprint: &[],
                    facing: None,
                    pitch: follow::OVERVIEW_PITCH,
                    highest_pitch: follow::HIGHEST_PITCH,
                };
                follow::overview(&shot, yaw_from, view, &room)
            }
            Focus::Follow if subject?.0.starts_with(SURVIVORS_KEY) => {
                let mut room = self.camera_room(css, Some(&subject?.1));
                let (standing, fallen, facing) = self.overview_figures(now_ms);
                // The closing portrait belongs to the survivors. Keep their heads
                // clear of the result ribbon, even as it animates onto the screen.
                room.frame.top = room.frame.top.max(0.19).min(room.frame.bottom * 0.5);
                if !standing.is_empty() && standing.len() <= 3 {
                    let facing = facing.map_or(yaw_from, |[x, z]| x.atan2(z));
                    return follow::portrait(
                        &standing,
                        facing,
                        follow::Take::insert(true),
                        view,
                        &room,
                    );
                }
                let shot = follow::Overview {
                    standing: &standing,
                    fallen: if standing.is_empty() { &fallen } else { &[] },
                    footprint: &[],
                    facing,
                    pitch: follow::Take::insert(true).pitch,
                    highest_pitch: follow::VICTORY_HIGHEST_PITCH,
                };
                follow::overview(&shot, yaw_from, view, &room)
            }
            Focus::Combatant(_) | Focus::Follow => {
                let (_, subject) = subject?;
                let room = self.camera_room(css, Some(subject));
                let pose = follow::compose(
                    subject,
                    &self.bystanders(subject, now_ms),
                    yaw_from,
                    view,
                    &room,
                );
                if let Focus::Combatant(id) = focus
                    && let Some(c) = self
                        .battle
                        .as_ref()?
                        .combatants
                        .iter()
                        .find(|c| c.id == *id)
                    && (c.hit_points <= 0
                        || pose_shown(&self.held_poses, c, now_ms) != Pose::Standing)
                {
                    // Foreground extras fade during the insert. Do not
                    // swing behind the falling body to dodge invisible actors.
                    let blast = self.exchange.contact().and_then(|(seq, _)| {
                        let battle = self.battle.as_ref()?;
                        let line = battle.feed.iter().find(|line| line.seq == seq)?;
                        let area = line.area.as_ref()?;
                        if !self.director.filming_fall()
                            || area.shape != "sphere"
                            || !area.intersects(c)
                        {
                            return None;
                        }
                        Some(battle.grid.square_centre_m(area.origin[0], area.origin[1]))
                    });
                    if blast.is_none()
                        && self.letterboxed
                        && !self.dev_panels
                        && self.planned_shot.as_ref().is_some_and(|p| {
                            p.take.is_some_and(|t| t.impact_strength() > 0.)
                                && p.key
                                    .split_once(TARGET_KEY)
                                    .and_then(|(_, tail)| tail.split('/').next())
                                    == Some(id.as_str())
                        })
                        && let Some(body) = self.models.anchors(id)
                        && let Some(insert) = follow::fall_insert(
                            subject.actor(),
                            self.camera.pose(),
                            body.head,
                            body.chest,
                            view,
                            &room,
                        )
                    {
                        return Some(insert);
                    }
                    return Some(follow::reaction(
                        subject.actor(),
                        self.camera.pose(),
                        blast,
                        &[],
                        view,
                        &room,
                    ));
                }
                Some(pose)
            }
        }
    }

    /// Where the follow films at this moment: the screen clear of the turn order and the panels
    /// shown (`follow::Frame::around`), the roll result ribbon avoided, the grid's scenery and the
    /// lowest the eye may be for `subject` (`lowest_eye_m`).
    fn camera_room(&self, css: (f32, f32), subject: Option<&Subject>) -> follow::Room {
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
            frame: follow::Frame::around(&panels, RESULT_CORNER),
            scenery: self
                .battle
                .as_ref()
                .map(|battle| follow::Scenery::of(&battle.grid))
                .unwrap_or_default(),
            view_cut: self.view_cut.enabled(),
            lowest_eye_m: self.lowest_eye_m(subject),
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
        let won = self
            .pause_told
            .as_ref()
            .and_then(|told| told.winner)
            .or_else(|| {
                // The combatant insert can finish a few frames before the HUD
                // acknowledges victory. Never cut back to the resolved attack.
                let outgoing = self.planned_shot.as_ref()?.take?;
                if matches!(outgoing.name, "landing" | "victory") {
                    battle
                        .winner
                        .as_deref()
                        .and_then(crate::wire::Side::from_key)
                } else {
                    None
                }
            });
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
                // The area lies on the floor: its centre at the lowest feet, not mid-height.
                let floor = standing
                    .iter()
                    .fold(f32::INFINITY, |low, figure| low.min(figure.feet[1]));
                let subject = Subject::Area {
                    actor: *first,
                    centre: [spread.centre[0], floor, spread.centre[2]],
                    radius_m: spread.radius_m,
                };
                return Some((format!("{SURVIVORS_KEY}{}", side.key()), subject));
            }
        }
        if let Some(group) = &self.reinforcement_shot
            && let Some(id) = group.ids.get(group.ids.len() / 2)
            && let Some(entry) = figure(id)
        {
            return Some((id.clone(), Subject::Idle(entry)));
        }
        let active = match focus {
            Focus::Combatant(id) => return Some((id.clone(), Subject::Idle(figure(&id)?))),
            Focus::Follow => {
                // Keep end-of-turn saving throws framed on their roller through reveal
                // even after the server advances `battle.active` to the next combatant,
                // unless the active caster is still performing their spell chant.
                let active_acting = self
                    .told_active
                    .as_deref()
                    .or(battle.active.as_deref())
                    .is_some_and(|id| self.models.is_acting(id, now_ms));
                if !active_acting
                    && let Some(roller) = self.dice.active_save_roller()
                    && battle.active.as_deref() != Some(roller)
                    && let Some(saving) = figure(roller)
                {
                    return Some((format!("save/{roller}"), Subject::Idle(saving)));
                }
                self.told_active.as_deref().or(battle.active.as_deref())?
            }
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
        // Initiative often advances on the same tick as the last step.
        // Keep the subject through the crest, yielding to the next action
        // before release. Manual focus, new movement and victory already won.
        if let Some(id) = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.strip_prefix("move/actor:"))
            && let Some(previous) = self.movers.get(id)
            // A queued attack owns the camera before the dice launch.
            // Latching them in the outgoing track can put the landing
            // outside the incoming two-shot on a slow frame.
            && self.dice.attack_sequence().is_none()
            && (0.0..825.).contains(&(now_ms - previous.walk.finished_ms()))
            && self
                .exchange
                .release()
                .or(self.exchange.contact())
                .is_none_or(|(_, at)| at < previous.walk.finished_ms() || now_ms + 475. < at)
            && let Some(walker) = figure(id)
        {
            return Some((
                id.to_owned(),
                Subject::Move {
                    walker,
                    ahead: walker.feet,
                },
            ));
        }
        // Ignore later blows in the same packet until their setup starts.
        let beat = self.exchange.contact().map(|(seq, _)| seq);
        let acted = battle.feed.iter().rev().find(|line| {
            if beat.is_some_and(|seq| line.seq > seq) {
                return false;
            }
            line.seq > self.turn_started_seq
                && line.actor.as_deref() == Some(active)
                && (line.target.is_some() || line.area.is_some() || !line.shots.is_empty())
        });
        if let Some(line) = acted
            && line.kind == SPELL_EVENT
            && let Some(id) =
                spell_subject(line, battle).or_else(|| crate::motion::Aim::action_target(line))
            && id != active
            && let Some(target) = figure(id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{id}"),
                Subject::TwoShot { actor, target },
            ));
        }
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
        if let Some(target_id) = acted.and_then(crate::motion::Aim::action_target)
            && target_id != active
            && let Some(target) = figure(target_id)
        {
            return Some((
                format!("{active}{TARGET_KEY}{target_id}"),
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
        let share = follow::figure_share(&subject.actor(), &goal, self.camera.fov, aspect);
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

    fn focal_plane(&self, camera: &CameraFrame, stage_ms: f64) -> f32 {
        let point = self.planned_shot.as_ref().and_then(|planned| {
            let take = planned.take?;
            if matches!(take.name, "victory" | "tableau" | "reinforcements") {
                return None;
            }
            if matches!(take.name, "landing" | "entrance" | "cast_portrait")
                && let Focus::Combatant(id) = self.director.focus()
            {
                let body = self.models.anchors(id)?;
                return Some(std::array::from_fn(|i| {
                    body.chest[i] * 0.12 + body.head[i] * 0.88
                }));
            }
            let shot = self.camera_shot.as_ref()?;
            if planned.key != shot.key {
                // Held shot (e.g. idle_flash): keep focus locked on the held shot's target
                // instead of pulling focus to the incoming unshown subject.
                return Some(planned.pose.target);
            }
            let subject = &shot.subject;
            if take.impact_strength() > 0.
                && let Some((actor, target)) = shot
                    .key
                    .strip_prefix("two_shot/actor:")
                    .and_then(|k| k.split_once(TARGET_KEY))
                && let (Some(a), Some(b)) =
                    (self.models.anchors(actor), self.models.anchors(target))
                && let Some(at) = planned.contact_ms
            {
                // Track the rendered actors through the step. Keep the nearer
                // hand sharp through contact before following the recoil.
                let age = (stage_ms - at) as f32;
                let ease = |t: f32| {
                    let u = t.clamp(0., 1.);
                    u * u * (3. - 2. * u)
                };
                let approach = ease((age + 580.) / 525.);
                let short = matches!(take.name, "engage" | "answer");
                let receive = ease((age - if short { 250. } else { 105. }) / 530.);
                let near = |hand: [f32; 3]| {
                    hand.iter()
                        .zip(b.chest)
                        .map(|(x, y)| (x - y).powi(2))
                        .sum::<f32>()
                };
                let hand = if short && let Some(anchors) = self.models.weapon_anchors(actor) {
                    std::array::from_fn(|i| {
                        0.5 * (anchors.grip_world_pos[i] + anchors.tip_world_pos[i])
                    })
                } else if near(a.right_hand) < near(a.left_hand) {
                    a.right_hand
                } else {
                    a.left_hand
                };
                return Some(std::array::from_fn(|i| {
                    let glove = a.chest[i] + (hand[i] - a.chest[i]) * 0.72 * approach;
                    let face = b.chest[i] + (b.head[i] - b.chest[i]) * 0.48 * receive;
                    let pull = if short {
                        0.12 + 0.07 * approach + 0.59 * receive
                    } else {
                        0.15 + 0.25 * approach + 0.38 * receive
                    };
                    glove + (face - glove) * pull
                }));
            }
            if let Subject::TwoShot { actor, target } = subject
                && matches!(take.name, "draw" | "receive")
            {
                let f = if take.name == "draw" { actor } else { target };
                let mut point = f.feet;
                point[1] += f.height_m * if take.name == "draw" { 0.80 } else { 0.64 };
                if take.name == "receive"
                    && let Some((seq, impact)) = self.exchange.contact()
                    && let Some(at) = self.stage.missile_at(seq, stage_ms)
                {
                    // Hand focus to the face as the missile reaches the body.
                    let u = ((impact - stage_ms) / 255.).clamp(0., 1.) as f32;
                    let rack = u * u * (3. - 2. * u);
                    return Some(std::array::from_fn(|i| {
                        point[i] + (at[i] - point[i]) * rack
                    }));
                }
                if take.name == "draw" {
                    let dx = target.feet[0] - actor.feet[0];
                    let dz = target.feet[2] - actor.feet[2];
                    let t = planned.contact_ms.map_or(0., |release| {
                        ((stage_ms - release + 540.) / 550.).clamp(0., 1.) as f32
                    });
                    let ease = t * t * (3. - 2. * t);
                    if let Some(body) = self
                        .battle
                        .as_ref()
                        .and_then(|b| b.active.as_deref())
                        .and_then(|id| self.models.anchors(id))
                    {
                        // Measure the actual sight line on this rig. Split
                        // focus between face and glove at full extension.
                        return Some(std::array::from_fn(|i| {
                            body.head[i] + (body.left_hand[i] - body.head[i]) * (0.42 * ease)
                        }));
                    }
                    let pull = ease * 0.37 / dx.hypot(dz).max(0.01);
                    point[0] += dx * pull;
                    point[2] += dz * pull;
                }
                return Some(point);
            }
            if take.name == "pass"
                && let Subject::TwoShot { actor, target } = subject
            {
                if let Some((seq, _)) = self.exchange.release()
                    && let Some(at) = self.stage.missile_at(seq, stage_ms)
                {
                    return Some(at);
                }
                let t = take.shot_phase(
                    stage_ms - planned.since_ms,
                    planned.contact_ms.map(|at| stage_ms - at),
                );
                let a = actor.middle();
                let b = target.middle();
                let u = 0.22 + 0.78 * (t * 1.55).min(1.);
                return Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * u));
            }
            let offset = planned.contact_ms.map_or(-1000., |at| stage_ms - at);
            follow::Take::focus_point(subject, offset)
        });
        camera.focus_depth(point)
    }

    /// Writes what `camera` films at `stage_ms` on the canvas as `data-*` attributes, for a
    /// capture to read with its screenshot: `camera-pitch-deg`, `camera-distance-m` (eye to look-at
    /// point), `camera-nearest-unit-m` (eye to the nearest combatant, standing or lying; empty
    /// without one), `camera-mode` (`follow`, `two_shot`, `overview`, `victory` or `free`) and the
    /// battle's `battle-round`, `battle-phase` and `battle-active`. Each is written only when it
    /// changes.
    fn publish_camera(&mut self, camera: &CameraFrame, stage_ms: f64) {
        let back: [f32; 3] = std::array::from_fn(|axis| camera.eye[axis] - camera.target[axis]);
        let distance_m = back.iter().map(|value| value * value).sum::<f32>().sqrt();
        let pitch_deg = back[1].atan2(back[0].hypot(back[2])).to_degrees();
        let nearest_m = self
            .table_figures(stage_ms)
            .iter()
            .map(|figure| follow::nearest_m(figure, camera.eye))
            .fold(f32::INFINITY, f32::min);
        let mode = match self.director.current(stage_ms) {
            Focus::Free => "free",
            Focus::Battle => "overview",
            Focus::Combatant(_) | Focus::Follow => match &self.camera_shot {
                Some(shot) if shot.key.contains(SURVIVORS_KEY) => "victory",
                Some(shot) if matches!(shot.subject, Subject::TwoShot { .. }) => "two_shot",
                _ => "follow",
            },
        };
        let mut measured_heights = self.models.measured_heights_m();
        measured_heights.sort_by(|a, b| a.0.cmp(&b.0));
        let unit_heights_json = {
            let mut entries = String::from("{");
            for (index, (id, height_m)) in measured_heights.iter().enumerate() {
                if index > 0 {
                    entries.push(',');
                }
                if let Ok(quoted) = serde_json::to_string(id) {
                    entries.push_str(&format!("{quoted}:{height_m:.3}"));
                }
            }
            entries.push('}');
            entries
        };
        let battle = self.battle.as_ref();
        let cast = match self.director.focus() {
            Focus::Combatant(id) if self.cast_review && self.pause.paused() => {
                battle.and_then(|b| b.combatants.iter().find(|actor| actor.id == *id))
            }
            _ => None,
        };
        let telemetry = vec![
            ("data-camera-pitch-deg", format!("{pitch_deg:.1}")),
            (
                "data-camera-lens-mm",
                format!("{:.1}", 10.125 * camera.projection[5]),
            ),
            (
                "data-camera-aperture",
                format!("{:.1}", self.camera.aperture),
            ),
            (
                "data-camera-take",
                self.planned_shot
                    .as_ref()
                    .and_then(|p| p.take)
                    .map_or(mode, |t| t.name)
                    .to_owned(),
            ),
            (
                "data-camera-focus-m",
                format!("{:.2}", self.focal_plane(camera, stage_ms)),
            ),
            ("data-camera-distance-m", format!("{distance_m:.2}")),
            (
                "data-camera-nearest-unit-m",
                if nearest_m.is_finite() {
                    format!("{nearest_m:.2}")
                } else {
                    String::new()
                },
            ),
            ("data-camera-mode", mode.to_owned()),
            (
                "data-camera-subject",
                match self.director.focus() {
                    Focus::Combatant(id) => id.clone(),
                    _ => String::new(),
                },
            ),
            (
                "data-battle-round",
                battle.map_or_else(String::new, |battle| battle.round.to_string()),
            ),
            (
                "data-battle-phase",
                battle.map_or_else(String::new, |battle| battle.phase.clone()),
            ),
            (
                "data-battle-active",
                battle
                    .and_then(|battle| battle.active.clone())
                    .unwrap_or_default(),
            ),
            ("data-unit-heights", unit_heights_json),
            (
                "data-cast",
                cast.map_or_else(String::new, |c| {
                    format!("{}-{}-{}", c.id, c.hit_points, c.maximum)
                }),
            ),
        ];
        for (index, (name, value)) in telemetry.iter().enumerate() {
            if self.camera_telemetry.get(index).map(|(_, shown)| shown) == Some(value) {
                continue;
            }
            if *name == "data-cast"
                && let Some(c) = cast
                && let Some(doc) = self.window.document()
            {
                if let Some(title) = doc.get_element_by_id("cast-name") {
                    title.set_text_content(Some(&c.name));
                }
                if let Some(detail) = doc.get_element_by_id("cast-role") {
                    detail.set_text_content(Some(&format!(
                        "{}  ·  {}/{} HP",
                        c.kind.replace('_', " "),
                        c.hit_points,
                        c.maximum
                    )));
                }
            }
            if let Err(error) = self.canvas.set_attribute(name, value) {
                web_sys::console::warn_1(
                    &format!("BATTLE camera telemetry {name}: {error:?}").into(),
                );
            }
        }
        self.camera_telemetry = telemetry;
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
        let blur_px = self.tilt.blur_px * strength * if wide { 0.25 } else { 1. };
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
    fn next_combatant(&self, previous: bool) -> Option<String> {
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
        let next = if previous {
            (index.unwrap_or(0) + ids.len().max(1) - 1) % ids.len().max(1)
        } else {
            index.map_or(0, |index| (index + 1) % ids.len().max(1))
        };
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
        if on {
            self.demo_start = DemoStart::Off;
            let _ = self.canvas.remove_attribute("data-preparing");
        }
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
        self.stage.stage(&line, &grid, &place_of, None, now_ms, &[]);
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
        let tick_start_ms = self.window.performance().map(|clock| clock.now());
        let play_ms = self.pause.play_ms(now_ms);
        self.stage.set_play_clock(now_ms, play_ms);
        // HUD changes can precede the pacing decision, including on skipped ticks.
        self.review.clock(now_ms, play_ms);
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
        self.frame(now_ms, due, tick_start_ms)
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

    fn frame(&mut self, now_ms: f64, due: Due, tick_start_ms: Option<f64>) -> Result<(), String> {
        let started_ms = self.window.performance().map(|clock| clock.now());
        let (width, height, css) = canvas_size(&self.window, &self.canvas);
        let wide_shot = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| matches!(t.name, "pass" | "establish" | "track" | "crane"));
        let (width, height) = crate::battle_cast::render_size(
            width,
            height,
            self.movers.len(),
            self.pacer.lock(),
            self.native_resolution,
            wide_shot,
        );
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
        self.models.set_breath(breath_ms, self.pause.paused());
        self.stage.set_breath(breath_ms);
        let stage_ms = self
            .cinema
            .advance(play_ms, &mut self.director, &mut self.stage);
        self.stage.set_stage_clock(now_ms, stage_ms);
        self.camera_ms = stage_ms;
        let attack = self.dice.attack_sequence();
        self.exchange.advance(stage_ms, attack);
        let reacting = self.cinema.reacting();
        // Preserve an existing matte across the roll handoff. Keep
        // target selection tied to the actual attack card above.
        let continuing = self.letterboxed
            && self
                .exchange
                .continues_roll(stage_ms, attack.or_else(|| self.dice.damage_source()));
        self.drive_camera(stage_ms, width as f32 / height.max(1) as f32, css);
        let dramatic_take = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| {
                matches!(
                    t.name,
                    "low"
                        | "cross"
                        | "cross_crit"
                        | "ots_crit"
                        | "profile_crit"
                        | "duel"
                        | "counter"
                        | "shoulder"
                        | "second_cut"
                        | "profile"
                        | "parry"
                        | "engage"
                        | "answer"
                        | "pass"
                        | "receive"
                        | "landing"
                        | "crane"
                )
            });
        let letterbox = (reacting || continuing || self.exchange.letterbox(stage_ms))
            && dramatic_take
            && self.gallery.is_none()
            && !self.intro.is_playing()
            && self
                .battle
                .as_ref()
                .is_some_and(|b| !b.paused && (b.phase == "running" || reacting));
        if self.letterboxed != letterbox
            && let Some(body) = self.window.document().and_then(|doc| doc.body())
        {
            let _ = body
                .class_list()
                .toggle_with_force("hero-impact", letterbox);
            self.letterboxed = letterbox;
        }
        self.follow_view_cut(stage_ms);
        self.play_gallery(stage_ms);
        // A dice moment keeps the two-shot: the throw shares the battlefield camera.
        let clear = matches!(self.grid_hold(), Hold::Clear | Hold::Dice);
        let directed = self
            .planned_shot
            .as_ref()
            .is_some_and(|plan| plan.take.is_some());
        let camera = self
            .cinema
            .film(self.camera.frame(width, height), clear, directed);
        self.measure_camera(&camera, css, stage_ms);
        self.publish_camera(&camera, stage_ms);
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
        self.scene_fx
            .begin(&self.gpu.device, stage_ms, self.movers.len(), &camera);
        if self.wildlife.ready(self.intro.before_call())
            && let Some(battle) = &self.battle
            && self.gallery.is_none()
        {
            let feet: Vec<_> = battle
                .combatants
                .iter()
                .filter_map(|actor| {
                    let at = self.movers.get(&actor.id)?.at(stage_ms);
                    let radius = f32::from(actor.size.squares()) * battle.grid.square_m * 0.38;
                    Some((df_rig::Vec3::from_array(at), radius))
                })
                .collect();
            // The lens can still be tight on the last portrait at the call.
            // Choose routes in the overview that will reveal them.
            let (view, fov) = self
                .planned_shot
                .as_ref()
                .filter(|_| matches!(self.director.current(stage_ms), Focus::Battle))
                .map_or((self.camera.pose(), self.camera.fov), |shot| {
                    (shot.pose, FIELD_OF_VIEW)
                });
            let calls = self.wildlife.scatter(
                stage_ms,
                &battle.grid,
                &feet,
                view,
                [fov, css.0 / css.1.max(1.)],
            );
            if let Some(audio) = &mut self.audio {
                audio.scatter(calls);
            }
        }
        let pose_start = self.review.enabled.then(|| self.now_ms());
        let anchors = self.place_figures(stage_ms);
        let pose_cost = pose_start.map_or(0., |start| self.now_ms() - start);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.perf.begin_gpu(&self.gpu.device, &mut encoder, now_ms);
        let cutaway = self.cutaway.as_ref().filter(|_| self.cutaway_on);
        let focus_m = (!matches!(self.director.focus(), Focus::Free))
            .then_some(self.camera.pose().distance_m);
        self.splats.set_view_cut(
            self.view_cut
                .shown()
                .map(|cut| view_cut::ViewCut { focus_m, ..*cut }),
        );
        let pictures = self
            .post
            .pictures(&self.gpu.device, width, height, &self.gpu.depth);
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
        self.scene_fx.prepare(
            &self.gpu,
            &mut encoder,
            &pictures.scene,
            &camera,
            &self.models,
            &self.overlay,
            self.movers.values().map(|m| m.at(stage_ms)),
        );
        self.perf.mark_gpu(&mut encoder, "cloth and shadows");
        let view_projection = camera.view_projection();
        let (previous, elapsed_ms) = self
            .previous_view
            .map_or((view_projection, 0.0), |(matrix, at_ms)| {
                (matrix, now_ms - at_ms)
            });
        self.previous_view = Some((view_projection, now_ms));
        // A long capture or frame hitch must not turn an entire camera move
        // into one exposure. Bound a directed shot to a 30 fps shutter interval.
        let interval = self.pacer.lock().interval_ms();
        let exposure_interval = if focus_m.is_some() {
            Some(interval.unwrap_or(1000. / 30.).min(1000. / 30.))
        } else {
            interval
        };
        // Let the viewer see the contact silhouette, then ease back to the
        // normal shutter during recovery. The rest of the swing keeps its trail.
        let clarity = self.exchange.contact().map_or(1., |(_, impact)| {
            let offset = (stage_ms - impact) as f32;
            let long_step = self
                .planned_shot
                .as_ref()
                .and_then(|shot| shot.take)
                .is_some_and(|take| take.unequal_pair());
            let t = if offset > 0. && long_step {
                // A long return can traverse several metres. Retain
                // the contact shutter while the first boot changes support.
                (offset - 320.) / 740.
            } else if offset > 0. {
                (offset - 125.) / 385.
            } else {
                // Resolve the turning shaft through the overhead wind-up.
                // The separate tip ribbon still records the travel.
                (-offset - 65.) / 320.
            }
            .clamp(0., 1.);
            let open = if offset < 0. && offset > -780. && self.exchange.release().is_none() {
                0.48 + 0.52 * ((-offset - 550.) / 230.).clamp(0., 1.)
            } else {
                1.
            };
            0.14 + (open - 0.14) * t * t * (3. - 2. * t)
        });
        // Keep the standing silhouette legible behind the falling
        // subject while the strike animation returns to its guard.
        let clarity = if self
            .planned_shot
            .as_ref()
            .is_some_and(|s| s.fall_partner.is_some())
        {
            clarity.min(0.32)
        } else {
            clarity
        };
        // Capture the fast cross-body wind-up clearly in a tight draw.
        // The bolt integrates its own exposure independently of actor blur.
        let clarity = self.exchange.release().map_or(clarity, |(_, release)| {
            let phase = ((stage_ms - release + 165.).abs() as f32 - 184.) / 163.;
            let t = phase.clamp(0., 1.);
            clarity.min(0.18 + 0.82 * t * t * (3. - 2. * t))
        });
        let exposure = Exposure {
            frame: &camera,
            previous: &previous,
            share: self.shutter.exposure_share(exposure_interval, elapsed_ms)
                * clarity
                * if focus_m.is_some() {
                    camera.pan_exposure(&previous) * 0.65
                } else {
                    1.
                },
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
            self.battle
                .as_ref()
                .and_then(|b| b.scene.as_ref())
                .is_some_and(|s| s.outdoors),
        );
        self.perf.mark_gpu(&mut encoder, "figures");
        let targets = DrawTargets {
            colour: &pictures.scene,
            velocity: &velocity,
            depth: &self.gpu.depth,
        };
        self.pbr_env_gen = self.splats.sync_pbr_environment(
            self.pbr_env_gen,
            |cubemap, exposure, rotation_deg| {
                self.models
                    .set_pbr_cubemap(&self.gpu.queue, cubemap, exposure, rotation_deg);
            },
        );
        self.models
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        self.models.draw(&mut encoder, &targets);
        self.scene_fx
            .draw(&self.gpu, &mut encoder, &targets, &camera, &previous);
        self.perf.mark_gpu(&mut encoder, "models");
        let models = &self.models;
        let stage = &self.stage;
        self.dice.draw_battle(
            &self.gpu,
            &mut encoder,
            BattleThrow {
                fall_insert: self
                    .planned_shot
                    .as_ref()
                    .and_then(|p| p.take)
                    .is_some_and(|t| t.name == "landing"),
                targets: &targets,
                camera: &camera,
                css: [css.0, css.1],
                grid: self.battle.as_ref().map(|battle| &battle.grid),
                // Compute the contact view only when a new throw latches.
                // The landing stays fixed in world space across the dolly.
                contact_view: &|kind| {
                    let plan = self.planned_shot.as_ref()?;
                    let take = plan.take?;
                    let at = plan.contact_ms?;
                    let attack = kind == crate::dice_roll::RollKind::Attack;
                    let Subject::TwoShot { actor, target } = self.camera_shot.as_ref()?.subject
                    else {
                        return None;
                    };
                    if let Some(framing) = plan.receive {
                        let mut lens = self.camera;
                        lens.set_pose(framing);
                        lens.fov = follow::Coverage::Receive.take().opening_fov(0.);
                        return Some(lens.frame(camera.width, camera.height));
                    }
                    let weapon = match take.name {
                        "engage" | "answer" | "cross" | "counter" | "shoulder" | "second_cut"
                        | "low" | "profile" | "duel" => {
                            let (seq, _) = self.exchange.contact()?;
                            let line = self.battle.as_ref()?.feed.iter().find(|l| l.seq == seq)?;
                            crate::weapons::srd_weapon_spec(line.cue.as_ref()?.attack.as_deref()?)?
                                .class
                        }
                        _ if take.unequal_pair() || take.name == "parry" => {
                            df_rig::WeaponClass::Polearm
                        }
                        _ => return None,
                    };
                    let horizon = if matches!(
                        take.name,
                        "answer" | "engage" | "parry" | "second_cut" | "shoulder"
                    ) {
                        2200.
                    } else {
                        600.
                    };
                    if !(0.0..horizon).contains(&(at - stage_ms)) {
                        return None;
                    }
                    // The attack dice leave the screen when damage starts.
                    // Project them through the earlier lens, before the push
                    // to contact would put them behind the defender.
                    let sample = if attack && matches!(take.name, "second_cut" | "shoulder") {
                        (at - crate::dice_moment::DAMAGE_THROW_MS as f64).max(stage_ms)
                    } else {
                        at
                    };
                    let delta = ((sample - at) * 0.001) as f32;
                    let mut lens = self.camera;
                    let mut pose = plan.sample(
                        &mut lens,
                        actor.feet,
                        sample,
                        self.director.settings().glide_s,
                    );
                    if take.name == "parry" {
                        pose.balance_parry(actor, target, (lens.fov, plan.aspect));
                    } else {
                        pose.balance_melee(
                            actor,
                            target,
                            (lens.fov, plan.aspect),
                            delta,
                            Some(weapon),
                            take.name == "answer",
                        );
                        if css.0 > 820. && css.1 > 500. {
                            pose.centre_hit(
                                actor,
                                target,
                                (lens.fov, plan.aspect),
                                delta,
                                Some(weapon),
                                self.exchange.hit_pan(sample),
                            );
                        }
                    }
                    lens.set_pose(pose);
                    Some(lens.frame(camera.width, camera.height))
                },
                take: self.planned_shot.as_ref().and_then(|p| p.take),
                // The grid reservations persist through a lunge. Include the
                // posed torso's footprint as well when placing a new throw.
                feet: &|| {
                    let mut feet: Vec<_> = self
                        .battle
                        .iter()
                        .flat_map(|b| &b.combatants)
                        // An isolated close-up has already removed the
                        // surrounding ranks. Their invisible silhouettes
                        // must not crowd dice back under the visible pair.
                        .filter(|c| {
                            self.in_the_way
                                .get(&c.id)
                                .is_none_or(|&a| a > IN_THE_WAY_FADE)
                        })
                        .filter_map(|c| {
                            Some(follow::Figure {
                                feet: self.movers.get(&c.id)?.at(stage_ms),
                                height_m: Self::drawn_height(models, stage, c),
                            })
                        })
                        .collect();
                    if let Some((actor, target)) = self
                        .camera_shot
                        .as_ref()
                        .and_then(|s| s.key.strip_prefix("two_shot/actor:"))
                        .and_then(|s| s.split_once(TARGET_KEY))
                    {
                        for id in [actor, target] {
                            if let (Some(body), Some(mover)) =
                                (self.models.anchors(id), self.movers.get(id))
                            {
                                let [x, y, z] = mover.at(stage_ms);
                                if (x - body.chest[0]).hypot(z - body.chest[2]) > 0.18
                                    && let Some(c) = self
                                        .battle
                                        .as_ref()
                                        .and_then(|b| b.combatants.iter().find(|c| c.id == id))
                                {
                                    feet.push(follow::Figure {
                                        feet: [body.chest[0], y, body.chest[2]],
                                        height_m: Self::drawn_height(models, stage, c),
                                    });
                                }
                            }
                        }
                    }
                    feet
                },
                sun: self.models.pbr_environment().settings().key_direction(),
            },
            play_ms,
            now_ms,
        );
        if self.review.enabled {
            self.dice
                .review_projection(&mut self.review, [css.0, css.1], play_ms);
        }
        self.stage
            .set_camera(&self.gpu.queue, &camera, &previous, stage_ms);
        self.stage
            .set_exposure(if blurring && !self.shutter.show_velocity {
                exposure.share
            } else {
                0.0
            });
        let logged_before = self.stage.logged().len();
        let lights = self.stage.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &targets,
            stage_ms,
        );
        self.perf.mark_gpu(&mut encoder, "vfx");
        let atmo_dt_s = if self.atmo_last_ms > 0.0 {
            ((now_ms - self.atmo_last_ms) / 1000.0).clamp(0.001, 0.1) as f32
        } else {
            0.016
        };
        self.atmo_last_ms = now_ms;
        let floor_y_m = self
            .battle
            .as_ref()
            .map_or(camera.target[1] - 0.9, |b| b.grid.origin_m[1]);
        let pbr_settings = self.models.pbr_environment().settings();
        self.atmosphere.draw(
            &self.gpu.device,
            &self.gpu.queue,
            &mut encoder,
            &pictures.scene,
            &self.gpu.depth,
            &camera,
            camera.target,
            floor_y_m,
            (now_ms / 1000.0) as f32,
            atmo_dt_s,
            &pbr_settings,
            lights,
            false,
        );
        self.play_sound(&camera, css, logged_before, stage_ms, now_ms);
        self.stage.flush_log(now_ms);
        let (source, marked) = if blurring {
            self.motion_blur.draw(&mut encoder, &pictures.moved);
            self.perf.mark_gpu(&mut encoder, "motion blur");
            (Source::Moved, &pictures.moved)
        } else {
            (Source::Scene, &pictures.scene)
        };
        if !self.shutter.show_velocity {
            self.scene_fx
                .expose(&self.gpu, &mut encoder, marked, &view_projection);
        }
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
        let mut glow = self.glow.uniform(now_ms);
        // Close lenses magnify the survey grid into floating crosses across
        // faces. Leave the explicit grid and inspection controls authoritative.
        if !self.inspecting
            && !self.overlay.full_lines()
            && !matches!(self.director.focus(), Focus::Free)
        {
            let portrait = self
                .planned_shot
                .as_ref()
                .is_some_and(|shot| shot.take.is_some());
            if portrait
                || self
                    .battle
                    .as_ref()
                    .is_some_and(|b| b.winner.is_some() || b.phase == "ended")
            {
                glow[2] = 0.;
            }
        }
        // A move lights only its own edges even when the cinematic lens
        // suppresses the resting survey grid. No flashes through finishers.
        let arrival =
            matches!(hold, Hold::Clear | Hold::Dice).then(|| self.glow.arrivals.sample(stage_ms));
        self.overlay
            .set_glow(&self.gpu.queue, glow, arrival.as_ref());
        self.overlay
            .draw_marks(&mut encoder, marked, &self.gpu.depth);
        self.perf.mark_gpu(&mut encoder, "marks");
        // A pause greys, darkens and softens the stilled battle under its screen, figures too.
        // Cast review keeps the simulation paused while the lens, lighting and
        // depth of field stay exactly as they would be during the fight.
        let paused = if self.cast_review {
            0.0
        } else {
            self.pause.shown(now_ms)
        };
        let (focused, centre, figures) = self.focus_tilt(&camera, css, stage_ms, now_ms);
        let mut figures = if paused > 0.0 { Vec::new() } else { figures };
        if paused <= 0.0
            && let Some(bounds) = self.dice.focus()
        {
            figures.insert(0, bounds);
            figures.truncate(MAX_FIGURES);
        }
        let grade = paused_grade(&self.cinema.grade(&self.grade), paused);
        let tilt = paused_tilt(&focused, paused);
        let pose = self.camera.pose();
        let patina_frame = PatinaFrame {
            time_s: (now_ms / 1000.0) as f32,
            pose,
            parallax: self.parallax.step(pose),
            paused,
        };
        let lens = if self.planned_shot.as_ref().is_some_and(|p| p.take.is_some())
            && self
                .tilt_controls
                .as_ref()
                .is_none_or(|panel| panel.lens.on())
            && paused <= 0.
            && !(blurring && self.shutter.show_velocity)
        {
            let mut lens = camera.depth_of_field(
                self.camera.aperture,
                self.battle.as_ref().map(|battle| &battle.grid),
                self.focal_plane(&camera, stage_ms),
            );
            if self.dice.focus().is_some() {
                lens[1][3] = 1.;
            }
            lens
        } else {
            [[0.; 4]; 2]
        };
        // The board's graphic focus band can cut a horizontal stripe
        // through the ground behind a close-up. Use optical depth alone
        // on directed shots. Keep explicit inspector settings available.
        let tilt = if lens[0][3] > 0. && !self.tilt_override && !self.dev_panels {
            TiltShiftSettings {
                enabled: false,
                ..tilt
            }
        } else {
            tilt
        };
        let finish = Finish {
            lens,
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
        let dice_cues = self.dice.take_cues();
        if let Some(audio) = &mut self.audio {
            audio.dice(&dice_cues, now_ms, self.dice.bounce(play_ms, css.0));
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        self.perf.gpu_submitted(&self.gpu.queue);
        self.gpu.queue.present(texture);
        // A clear or partially streamed frame is not the opening shot.
        if self.demo_start != DemoStart::Off
            && let Some(battle) = &self.battle
        {
            let eligible = self.gallery.is_none()
                && battle.paused
                && battle.phase == "running"
                && battle.script_error.is_none()
                && battle.winner.is_none();
            let ready = eligible && self.splats.playable();
            // A slow first decode is still making progress. Give the scan
            // the remainder of the bounded warm-up before starting the fight.
            let streaming = eligible && !ready && self.splats.streaming();
            if self
                .demo_start
                .present_stream(now_ms, eligible, ready, streaming)
            {
                self.hold_battle(false);
            }
            let preparing = self.demo_start != DemoStart::Off;
            if preparing != self.canvas.has_attribute("data-preparing") {
                if preparing {
                    let _ = self.canvas.set_attribute("data-preparing", "");
                } else {
                    let _ = self.canvas.remove_attribute("data-preparing");
                }
            }
        }
        let cpu_ms = match (started_ms, self.window.performance()) {
            (Some(started), Some(clock)) => clock.now() - started,
            _ => 0.0,
        };
        self.perf
            .presented(now_ms, due, cpu_ms, self.pacer.lock(), self.pacer.skips());
        if self.review.enabled {
            let key = self.camera_shot.as_ref().map_or("free", |s| s.key.as_str());
            let take = self
                .planned_shot
                .as_ref()
                .and_then(|p| p.take)
                .map_or("wide", |t| t.name);
            if let Some((seq, _)) = self.exchange.release()
                && let Some(at) = self.stage.missile_at(seq, stage_ms)
            {
                let [x, y] = camera.project(at, css.0, css.1).unwrap_or([-1., -1.]);
                self.review.note(
                    seq,
                    "flight",
                    format!(
                        "stage:{stage_ms:.1}/x:{:.3}/y:{:.3}/depth:{:.2}/focus:{:.2}/take:{take}",
                        x / css.0.max(1.),
                        y / css.1.max(1.),
                        camera.focus_depth(Some(at)),
                        lens[0][2]
                    ),
                );
            }
            if take == "landing"
                && let Focus::Combatant(id) = self.director.focus()
                && let Some(body) = self.models.anchors(id)
            {
                let [x, y] = camera
                    .project(body.head, css.0, css.1)
                    .unwrap_or([-1., -1.]);
                let depth = camera.focus_depth(Some(body.head));
                let coc = lens[0][3] * (1. - lens[0][2] / depth).abs();
                self.review.note(self.acted_seq, "fall_focus", format!(
                    "actor:{id}/stage:{stage_ms:.1}/x:{:.3}/y:{:.3}/depth:{depth:.4}/focus:{:.4}/\
                     coc_px:{coc:.3}",
                    x/css.0.max(1.),y/css.1.max(1.),lens[0][2]
                ));
            }
            self.review.note(
                self.acted_seq,
                "workload",
                format!(
                    "stage:{stage_ms:.1}/models:{}/visible:{}/cloth:{}/pose_ms:{pose_cost:.2}",
                    self.models.drawn_count(),
                    self.models.visible_count(),
                    self.scene_fx.active_cloth()
                ),
            );
            let arrive_gap_ms = tick_start_ms.map_or(0.0, |s| (s - now_ms).max(0.0));
            let pre_pacer_ms = match (tick_start_ms, started_ms) {
                (Some(t0), Some(t1)) => (t1 - t0).max(0.0),
                _ => 0.0,
            };
            if due.late_ms >= 80.0 || arrive_gap_ms >= 40.0 {
                let late_ms = due.late_ms;
                self.review.note(
                    self.acted_seq,
                    "stall",
                    format!(
                        "stage:{stage_ms:.1}/arrive_gap:{arrive_gap_ms:.1}/\
                         pre:{pre_pacer_ms:.1}/cpu:{cpu_ms:.1}/\
                         pose:{pose_cost:.2}/late:{late_ms:.1}/take:{take}"
                    ),
                );
            }
            self.review.frame(crate::review::Frame {
                seq: if key.starts_with("two_shot/") {
                    self.exchange.contact().map_or(self.acted_seq, |c| c.0)
                } else {
                    self.acted_seq
                },
                stage: stage_ms,
                cpu: cpu_ms,
                submit: self.now_ms(),
                late: due.late_ms,
                skips: self.pacer.skips(),
                fps: self.pacer.lock().key(),
                bars: self.letterboxed,
                sound: if self.muted {
                    "muted"
                } else {
                    self.audio.as_ref().map_or("off", |a| a.review_state())
                },
                take,
                key,
                eye: camera.eye,
                aim: camera.target,
                mm: 10.125 * camera.projection[5],
                aperture: self.camera.aperture,
                focus: lens[0][2],
            });
            self.review.flush(&self.level.id);
        }
        let frame_log = self
            .perf
            .log_entries(now_ms, cpu_ms, self.models.drawn_count());
        if !frame_log.is_empty() {
            self.stage.record(frame_log, LogClock::Page);
        }
        // The two-shot's target (its key's `/target:<id>`), whose plate always shows.
        let target = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.split_once(TARGET_KEY))
            .map(|(_, id)| id);
        self.hud.frame_fall(self.director.filming_fall());
        self.hud.set_target(target);
        let route = self
            .camera_shot
            .as_ref()
            .and_then(|shot| shot.key.strip_prefix("move/actor:"))
            .and_then(|id| self.movers.get(id))
            .filter(|m| (m.walk.finished_ms() - stage_ms).abs() < 870.)
            .map_or(&[][..], |m| m.walk.route());
        let mut occupied = self
            .hud
            .place_labels(&camera, css.0, css.1, &anchors, route);
        // Keep numbers alongside the reacting face, even as the lens moves
        // and the label slides out of its way.
        let receiving = self
            .planned_shot
            .as_ref()
            .and_then(|shot| shot.take)
            .is_some_and(|take| {
                matches!(take.name, "receive" | "pass" | "landing")
                    || (take.impact_strength() > 0. && self.exchange.contact().is_some())
            });
        if self.letterboxed && css.0 > 820. && css.1 > 500. && css.0 / css.1 >= 4. / 3. {
            occupied.push([0., 0., css.0, css.1 * 0.09]);
            occupied.push([0., css.1 * 0.91, css.0, css.1 * 0.09]);
        } else if receiving {
            occupied.push([css.0 * 0.77, 0., css.0 * 0.23, css.1]);
            occupied.push([css.0 * 0.39, 0., css.0 * 0.22, css.1 * 0.11]);
        }
        let acting = self.battle.as_ref().and_then(|b| b.active.as_deref());
        let casualty_id = match self.director.focus() {
            Focus::Combatant(id) if self.director.filming_fall() => Some(id.as_str()),
            _ => None,
        };
        // A lethal hit removes the defender's nameplate immediately.
        // Keep protecting the moving face until the reaction shot ends.
        for id in anchors
            .keys()
            .map(String::as_str)
            .chain(casualty_id)
            .chain(target.filter(|id| receiving && !anchors.contains_key(*id)))
            .chain(acting.filter(|id| receiving && !anchors.contains_key(*id)))
        {
            if let Some(body) = self.models.anchors(id)
                && let Some([x, y]) = camera.project(body.head, css.0, css.1)
            {
                let r = camera
                    .project(body.chest, css.0, css.1)
                    .map_or(22., |[cx, cy]| (cx - x).hypot(cy - y) * 0.74)
                    .clamp(16., css.1.max(200.) * 0.105);
                // A strapped prop can extend above the crown in a
                // profile close-up. Protect that silhouette during recoil.
                let crown = if receiving && r > css.1 * 0.065 {
                    2.05
                } else {
                    1.45
                };
                occupied.push([x - r, y - r * crown, 2. * r, (crown + 1.) * r]);
                if receiving && let Some([cx, cy]) = camera.project(body.chest, css.0, css.1) {
                    let half_width = (1.7 * r).max(css.1 * 0.12);
                    let depth = (cy - y).abs().max(r).max(css.1 * 0.115);
                    // The impact is often below the chest on a tall model.
                    // Reserve the full shoulder-to-belt span, not only the face.
                    occupied.push([cx - half_width, cy - depth, 2. * half_width, 2.65 * depth]);
                }
            }
        }
        let landing = self
            .planned_shot
            .as_ref()
            .and_then(|p| p.take)
            .is_some_and(|t| t.name == "landing");
        self.cinema.place(&camera, css, stage_ms, &occupied, |id| {
            let fell = landing && casualty_id == Some(id);
            if !fell && !receiving {
                return None;
            }
            self.models.anchors(id).map(|body| (body.head, fell))
        });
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
        let impacts = std::mem::take(&mut self.models.gear_impacts);
        let body_impacts = std::mem::take(&mut self.models.body_impacts);
        let Some(audio) = &mut self.audio else {
            return;
        };
        if !impacts.is_empty() {
            audio.scatter(impacts.into_iter().map(|hit| hit.play(stage_ms)).collect());
        }
        if !body_impacts.is_empty() {
            audio.scatter(
                body_impacts
                    .into_iter()
                    .map(|(cause, pt)| crate::audio_cues::Play {
                        sound: "body_fall".to_owned(),
                        at_ms: stage_ms,
                        anchor: Anchor::Point(pt),
                        gain_db: 0.0,
                        seq: None,
                        cause,
                        visual: true,
                    })
                    .collect(),
            );
        }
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
                let optical = !self.dev_panels
                    && !self.tilt_override
                    && self.planned_shot.as_ref().is_some_and(|p| p.take.is_some());
                self.tilt.enabled = optical || !self.tilt.enabled;
                self.tilt_override = true;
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
                self.muted = !self.muted;
                if let Some(audio) = &mut self.audio {
                    audio.set_muted(self.muted);
                }
                event.prevent_default();
            }
            "KeyB" => {
                self.toggle_rear_control(now_ms);
                event.prevent_default();
            }
            "KeyW" | "KeyS" | "KeyA" | "KeyD" | "ShiftLeft" | "ShiftRight" | "ControlLeft"
            | "ControlRight"
                if self.rear.active =>
            {
                self.set_rear_key(code.as_str(), true);
                event.prevent_default();
            }
            "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
                if self.rear.active && self.gallery.is_none() =>
            {
                self.set_rear_key(code.as_str(), true);
                event.prevent_default();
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
                if self.rear.active {
                    if let Some(id) = self.next_combatant(event.shift_key()) {
                        self.bind_rear_actor(id, now_ms);
                    }
                } else if let Some(id) = self.next_combatant(event.shift_key()) {
                    if self.cast_review {
                        self.director.hold_portrait(id, self.camera_ms);
                    } else {
                        self.director
                            .hold(Focus::Combatant(id), "key", self.camera_ms);
                    }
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
            "KeyP" | "KeyN" | "KeyR" => {
                self.demo_start = DemoStart::Off;
                let _ = self.canvas.remove_attribute("data-preparing");
                self.dev_action(match code.as_str() {
                    "KeyP" => path::PAUSE,
                    "KeyN" => path::STEP,
                    _ => path::RESET,
                });
            }
            _ => {}
        }
    }

    fn key_up(&mut self, event: &KeyboardEvent) {
        self.set_rear_key(event.code().as_str(), false);
    }

    fn set_rear_key(&mut self, code: &str, down: bool) {
        match code {
            "KeyW" | "ArrowUp" => self.rear.keys[0] = down,
            "KeyS" | "ArrowDown" => self.rear.keys[1] = down,
            "KeyA" | "ArrowLeft" => self.rear.keys[2] = down,
            "KeyD" | "ArrowRight" => self.rear.keys[3] = down,
            "ShiftLeft" | "ShiftRight" => self.rear.keys[4] = down,
            "ControlLeft" | "ControlRight" => self.rear.keys[5] = down,
            _ => {}
        }
    }

    fn bind_rear_actor(&mut self, id: String, now_ms: f64) {
        if let Some(prev) = self.rear.actor.as_deref() {
            self.models.set_crouching(prev, false);
        }
        let Some(mover) = self.movers.get(&id) else {
            return;
        };
        let pos = mover.at(now_ms);
        let heading = mover.heading;
        self.rear.actor = Some(id);
        self.rear.position = pos;
        self.rear.vel = [0.0, 0.0];
        self.rear.heading = heading;
        self.rear.distance_m = 0.0;
        self.rear.started_ms = now_ms;
        self.rear.stopped_ms = None;
        self.rear.speed_m_s = 0.0;
        self.rear.last_ms = now_ms;
        let mut pose = self.camera.pose();
        pose.target = [pos[0], pos[1] + 1.35, pos[2]];
        pose.yaw = heading + std::f32::consts::PI;
        pose.pitch = 0.26;
        pose.distance_m = 3.8;
        self.camera.set_pose(pose);
    }

    fn toggle_rear_control(&mut self, now_ms: f64) {
        if self.rear.active {
            if let Some(prev) = self.rear.actor.as_deref() {
                self.models.set_crouching(prev, false);
            }
            self.rear.active = false;
            self.rear.crouching = false;
            self.rear.keys = [false; 6];
            self.rear.speed_m_s = 0.0;
            if let Some(controls) = &self.camera_controls {
                controls.rear.set(false);
            }
            self.hud
                .set_inspect(self.inspecting.then_some(INSPECT_HINT));
            return;
        }
        let chosen = match self.director.focus() {
            Focus::Combatant(id) if self.movers.contains_key(id) => Some(id.clone()),
            _ => self.battle.as_ref().and_then(|battle| {
                battle
                    .combatants
                    .iter()
                    .find(|c| {
                        c.side == Side::Heroes
                            && c.hit_points > 0
                            && self.movers.contains_key(&c.id)
                    })
                    .or_else(|| {
                        battle
                            .combatants
                            .iter()
                            .find(|c| c.hit_points > 0 && self.movers.contains_key(&c.id))
                    })
                    .map(|c| c.id.clone())
            }),
        };
        let Some(id) = chosen else {
            return;
        };
        self.rear.active = true;
        self.rear.crouching = false;
        self.rear.keys = [false; 6];
        self.bind_rear_actor(id, now_ms);
        self.director.manual(self.camera_ms);
        if let Some(controls) = &self.camera_controls {
            controls.rear.set(true);
        }
        self.hud.set_inspect(Some(REAR_CONTROL_HINT));
    }

    fn step_rear_control(&mut self, now_ms: f64) {
        if !self.rear.active {
            return;
        }
        let dt = ((now_ms - self.rear.last_ms) * 0.001).clamp(0.0, 0.1) as f32;
        self.rear.last_ms = now_ms;
        if dt <= 0.0 {
            return;
        }
        let acting = self
            .rear
            .actor
            .as_deref()
            .is_some_and(|id| self.models.is_acting(id, now_ms));
        let fwd_input = f32::from(self.rear.keys[0]) - f32::from(self.rear.keys[1]);
        let right_input = f32::from(self.rear.keys[3]) - f32::from(self.rear.keys[2]);
        self.rear.crouching = self.rear.keys[5];
        self.rear.sprinting = self.rear.keys[4] && !self.rear.crouching;
        if let Some(id) = self.rear.actor.as_deref() {
            self.models.set_crouching(id, self.rear.crouching);
        }
        let mag = fwd_input.hypot(right_input);
        let base_speed = if self.rear.crouching {
            1.45
        } else if self.rear.sprinting {
            4.8
        } else {
            2.4
        };
        // Keep natural combat footing speed while swinging/blocking so the upper-body layer
        // plays cleanly over the grounded lower-body stride.
        let max_speed = if acting {
            base_speed * 0.72
        } else {
            base_speed
        };
        let (target_vx, target_vz) = if mag > 0.01 {
            let yaw = self.camera.pose().yaw;
            let (sin_y, cos_y) = yaw.sin_cos();
            let forward = [-sin_y, -cos_y];
            let right = [cos_y, -sin_y];
            let dir_x = (forward[0] * fwd_input + right[0] * right_input) / mag;
            let dir_z = (forward[1] * fwd_input + right[1] * right_input) / mag;
            (dir_x * max_speed, dir_z * max_speed)
        } else {
            (0.0, 0.0)
        };
        // Exponential velocity smoothing: crisp acceleration, natural deceleration into stop.
        let rate = if mag > 0.01 { 12.0 } else { 7.5 };
        let vel_alpha = 1.0 - (-rate * dt).exp();
        self.rear.vel[0] += (target_vx - self.rear.vel[0]) * vel_alpha;
        self.rear.vel[1] += (target_vz - self.rear.vel[1]) * vel_alpha;
        let linear_speed = self.rear.vel[0].hypot(self.rear.vel[1]);

        let mut ang_vel = 0.0_f32;
        if linear_speed > 0.08 {
            let target_heading = self.rear.vel[0].atan2(self.rear.vel[1]);
            let diff = follow::wrapped(target_heading - self.rear.heading);
            let turn_alpha = 1.0 - (-8.5 * dt).exp();
            let step_rad = diff * turn_alpha;
            self.rear.heading = follow::wrapped(self.rear.heading + step_rad);
            ang_vel = (step_rad / dt).abs();
        }

        let nx = self.rear.position[0] + self.rear.vel[0] * dt;
        let nz = self.rear.position[2] + self.rear.vel[1] * dt;
        let ny = self
            .battle
            .as_ref()
            .and_then(|battle| crate::dice_floor::surface(&battle.grid, nx, nz))
            .unwrap_or(self.rear.position[1]);
        self.rear.position = [nx, ny, nz];

        // Couple angular turn rate into effective stride distance so sharp turns step the boots
        // through the foot-placement gait rather than sliding them in place.
        let effective_speed = linear_speed.max(ang_vel * 0.65);
        if effective_speed > 0.12 {
            if self.rear.speed_m_s <= 0.12 {
                self.rear.started_ms = now_ms;
            }
            self.rear.stopped_ms = None;
            self.rear.speed_m_s = effective_speed;
            self.rear.distance_m += effective_speed * dt;
        } else {
            if self.rear.speed_m_s > 0.12 {
                self.rear.stopped_ms = Some(now_ms);
            }
            self.rear.vel = [0.0, 0.0];
            self.rear.speed_m_s = 0.0;
        }
    }

    fn update_rear_camera(&mut self, now_ms: f64, lowest_eye_m: f32) {
        let mut pose = self.camera.pose();
        let eye_h = if self.rear.crouching { 1.02 } else { 1.35 };
        let goal = [
            self.rear.position[0],
            self.rear.position[1] + eye_h,
            self.rear.position[2],
        ];
        let blend = 0.22_f32;
        for i in 0..3 {
            pose.target[i] += (goal[i] - pose.target[i]) * blend;
        }
        if self.drag.is_none()
            && self.rear.speed_m_s > 0.05
            && self.rear.keys[0]
            && !self.rear.keys[1]
        {
            let behind = self.rear.heading + std::f32::consts::PI;
            let diff = follow::wrapped(behind - pose.yaw);
            pose.yaw += diff * 0.06;
        }
        let _ = now_ms;
        self.camera.set_pose(pose);
        self.camera.set_lowest_eye(lowest_eye_m);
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

    fn release_pointer(&mut self, event: &PointerEvent) {
        let was_drag = self.drag.take();
        if self.rear.active
            && let Some(actor) = self.rear.actor.clone()
            && was_drag.is_none_or(|(_, _, _, moved)| !moved)
        {
            let play_ms = self.pause.play_ms(self.now_ms());
            let action = match event.button() {
                0 => Some(crate::models::AnimState::Melee),
                2 => Some(crate::models::AnimState::Parry),
                _ => None,
            };
            if let Some(state) = action {
                self.models.trigger_act(&actor, state, play_ms);
            }
        }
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
    on(app, window, "keyup", true, |app, event| {
        if let Some(event) = event.dyn_ref::<KeyboardEvent>() {
            app.key_up(event);
        }
    })?;
    on(app, window, "blur", true, |app, _| {
        app.rear.keys = [false; 6];
        app.rear.crouching = false;
        app.rear.speed_m_s = 0.0;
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
        on(app, canvas, kind, true, |app, event| {
            if let Some(event) = event.dyn_ref::<PointerEvent>() {
                app.release_pointer(event);
            } else {
                app.drag = None;
            }
        })?;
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

/// A line or sphere has squares but no attack target. Frame the actual defender
/// closest to the epicentre (the far defender on a line).
fn spell_subject<'a>(line: &FeedLine, battle: &'a BattleView) -> Option<&'a str> {
    let area = line.area.as_ref()?;
    let caster = battle
        .combatants
        .iter()
        .find(|c| Some(c.id.as_str()) == line.actor.as_deref())?;
    battle
        .combatants
        .iter()
        .filter(|c| c.side != caster.side && area.intersects(c))
        .min_by_key(|c| {
            let d = (i64::from(c.col) - i64::from(area.origin[0])).pow(2)
                + (i64::from(c.row) - i64::from(area.origin[1])).pow(2);
            if area.shape == "line" { -d } else { d }
        })
        .map(|c| c.id.as_str())
}
