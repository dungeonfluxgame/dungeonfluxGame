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

mod camera;
mod controls;
mod figures;
mod framing;
mod gpu;
mod hud;
mod init;
mod input;
mod network;
mod render_loop;
mod state;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlCanvasElement, HtmlElement, Window};

use countersplat_render::camera::Mat4;

use crate::atmosphere::gpu::AtmosphereStage;
use crate::audio_mixer::BattleAudio;
use crate::camera::OrbitCamera;
use crate::cinema::Cinema;
use crate::controls::{ControlPanel, Toggle};
use crate::dice_stage::DiceStage;
use crate::director::Director;
use crate::effects::Effects;
use crate::figures::Pose;
use crate::focus::Band;
use crate::follow;
use crate::gallery::Gallery;
use crate::grid_glow::GridGlow;
use crate::hud::{Hud, show_message};
use crate::intro_page::IntroPlayer;
use crate::model_stage::ModelStage;
use crate::motion_blur::MotionBlur;
use crate::overlay::Overlay;
use crate::pacing::Pacer;
use crate::patina::Parallax;
use crate::pause::{DemoStart, PauseClock, PauseSummary};
use crate::pause_page::PausePage;
use crate::perf::PerfPanel;
use crate::post::{PatinaControls, PostPass};
use crate::shutter::ShutterSettings;
use crate::splat::{Cutaway, SplatLevel};
use crate::turn_order_page::TurnOrderPanel;
use crate::vfx_stage::VfxStage;
use crate::view_cut::ViewCutFollow;
use crate::wire::{
    BattleView, CombatantView, GradeSettings, LevelEntry, PatinaSettings, TiltShiftSettings,
    VfxLogEntry, VfxPhase,
};

pub(crate) use self::gpu::{Gpu, canvas_size, sleep_ms};

use self::camera::{CameraShot, PlannedShot};
use self::controls::{CameraControls, GradeControls, ShutterControls, TiltControls};
use self::figures::Mover;
use self::framing::FocusEase;
use self::hud::NarrationDue;
use self::input::{Drag, RearControl};
use self::state::ReinforcementShot;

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
/// The page address's render resolution target parameter (`720p` or `1080p`).
const RESOLUTION_PARAMETER: &str = "res";
/// The page address's opening parameter: `0` turns the battle's opening off.
const INTRO_PARAMETER: &str = "intro";

/// Current monotonic page timestamp in milliseconds from `window.performance()`.
fn performance_now_ms(window: &Window) -> f64 {
    window.performance().map_or(0.0, |clock| clock.now())
}

/// Builds a `feel:*` diagnostic log entry on the page or stage clock.
fn feel_entry(
    recipe: &str,
    part: String,
    phase: VfxPhase,
    at_ms: f64,
    duration_ms: f64,
) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: recipe.to_owned(),
        part,
        phase,
        at_ms,
        duration_ms,
        hit: None,
        play_ms: None,
    }
}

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
        if let Err(problem) = init::run(&document).await {
            show_message(&document, &problem);
        }
    });
}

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
    render_resolution: Option<crate::battle_cast::RenderResolution>,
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
