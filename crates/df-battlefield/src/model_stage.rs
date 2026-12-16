//! The rigged figures on the GPU (planning/battle-models.md, "Drawing and driving"). It reads the
//! models manifest, the bone conventions and the standard clips once, then each character a
//! battle's figures need, lazily and in parallel (all through `wire::path::MODEL_FILE`): the
//! rigged GLB is read by `df-rig`, its base colour, normal map and roughness decoded by the
//! browser at most `MOST_TEXTURE_PX` a side. A figure shows its sprite until its model is ready,
//! and keeps it when its model fails. Each frame every modelled figure's [`Animator`] gives its
//! standard pose, which is retargeted to its rig, kept on its base (`animator::ground_lift`) and
//! skinned on the GPU; the figures are drawn after the bases and
//! before the effects, depth-tested against the splats, writing their motion for the blur. Lit as
//! the scene (a sky and ground ambient, the key light, a rim in the figure's side colour) and
//! dressed in its conditions' body looks (`status::BodyLook`). Each frame also gives each figure's
//! posed hands, chest and head ([`BodyAnchors`]) for its effects. Each model load (or failure) and
//! change of state is an `anim:` entry in the effect log. The figures are anti-aliased (`aa`,
//! planning/battle-models.md, "Anti-aliasing"): with multisampling on they are shaded into their
//! own four-sample layer, resolved and laid over the scene, then their depth and velocity are
//! written one sample a pixel; the tool panel's "Figures" switch turns it off, and each mode is
//! logged as `feel:aa`. Their pictures are filtered anisotropically.

mod cues;
mod lighting;
mod loader;
mod materials;
mod placement;
mod rig;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use df_rig::{IkBackend, Mat4, RigProfile, RiggedModel, Transform};

use crate::aa::AaMode;
use crate::animator::{Animator, BodyAnchors, Footing, Pace};
use crate::controls::Toggle;
use crate::dropped_gear;
use crate::figures::Pose;
use crate::models::AnimProfile;
use crate::motion_driver::MotionLibrary;
use crate::pbr::gpu::PbrEnvironment;
use crate::vfx_stage::ModelLook;
use crate::weapon_hold::{FigureHands, FigureHolds, HandClosing};
use crate::weapons::{
    BladeSwingSample, BowstringDraw, LoadoutStance, WeaponAnchors, WeaponManifest, WeaponSlotKind,
};
use crate::wire::{CreatureSize, VfxLogEntry, WeaponLoadout};

use self::cues::PendingCue;
use self::lighting::{AaPipelines, Layer, PipelineCheck};
use self::loader::{Inbox, Shared};

const SHADER: &str = include_str!("model.wgsl");
/// The figures' layer laid over the scene (`aa`).
const LAYER_SHADER: &str = include_str!("aa.wgsl");
/// The camera uniform: two matrices, the eye and clock, the view's size.
const CAMERA_BYTES: u64 = 160;
/// A figure's uniform: two matrices, the tint, the flash, the looks, its body frame, its rim,
/// its body looks, PBR material factors, and linear emissive factor.
const FIGURE_BYTES: u64 = 320;
/// The normal map and roughness of a model without them: flat, fairly rough, not metal.
const FLAT_NORMAL: [u8; 4] = [128, 128, 255, 255];
const PLAIN_ROUGHNESS: [u8; 4] = [255, 200, 0, 255];
/// The largest base colour / PBR picture kept on the GPU, in pixels a side.
/// Preserves Tripo H3.5's native 2048x2048 PBR maps (albedo, NormalGL, ORM) without downscaling.
const MOST_TEXTURE_PX: u32 = 2048;
/// How far a posed figure can reach from its middle, in its standing heights: lying, arms
/// overhead or a weapon swung out. Its sphere bounds the layer's composite (`aa::screen_rect`).
const REACH_HEIGHTS: f32 = 1.25;
/// The most a picture is filtered across at a grazing angle (WebGPU's highest).
const ANISOTROPY: u16 = 16;

/// How a figure is drawn as a model, for a cue: its art id and custom model URL, and its
/// animation profile.
pub type CueFigure<'a> = ((Option<&'a str>, Option<&'a str>), &'a AnimProfile);

/// A rigid weapon mesh on the GPU sharing `model.wgsl`'s 6-stream vertex layout and 1-joint
/// identity skinning buffer (`self.weapon_joints`).
struct WeaponMeshGpu {
    haft_bounds: Option<crate::weapon_hold::HaftBounds>,
    haft_edge: Option<[f32; 3]>,
    shape: dropped_gear::Shape,
    prop_profile: crate::cloth_mesh::props::PropProfile,
    base_colour_factor: [f32; 4],
    pbr_factors: [f32; 4],
    emissive_factor: [f32; 3],
    vertices: [wgpu::Buffer; 6],
    indices: wgpu::Buffer,
    index_count: u32,
    pictures: wgpu::BindGroup,
}

enum WeaponSlot {
    Loading,
    Ready(Box<WeaponMeshGpu>),
    Failed,
}

/// Per-combatant stance and cue tracking for live weapon draw/stow switching.
#[derive(Debug, Clone)]
struct LoadoutState {
    equipment: crate::equipment::Changes,
    stance: LoadoutStance,
    active_attack_id: Option<String>,
    // The step must return along its original line even when the rules
    // switch to a surviving target partway through the recovery.
    step_target: Option<(u64, [f32; 3], Option<df_rig::WeaponClass>)>,
    punch: Option<crate::animator::Punch>,
    missed: bool,
}

/// One weapon instance drawn on a modelled figure this frame.
struct WeaponInstanceGpu {
    slot: WeaponSlotKind,
    mesh_id: String,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    previous: Option<Mat4>,
    carry: Option<crate::battle_fall::Carry>,
    release: dropped_gear::Slot,
    active_this_frame: bool,
}

/// A character on the GPU.
struct Character {
    model: RiggedModel,
    profile: RigProfile,
    footing: Footing,
    /// From its own units to its height on the battlefield.
    scale: f32,
    /// Its hips' height on the battlefield, in metres.
    hip_height_m: f32,
    /// Its hands as measured at its drawn size, for the weapons a machine-driven figure holds.
    hands: FigureHands,
    /// Whether each skin joint belongs to either arm subtree, precomputed once at upload.
    arm_joints: Vec<bool>,
    base_colour_factor: [f32; 4],
    pbr_factors: [f32; 4],
    emissive_factor: [f32; 3],
    vertices: [wgpu::Buffer; 6],
    indices: wgpu::Buffer,
    index_count: u32,
    pictures: wgpu::BindGroup,
}

enum Slot {
    Loading,
    Ready(Box<Character>),
    Failed,
}

const FOOT_HANDOFF_MS: f64 = 140.0;
const LEG_BONES: [df_rig::StandardBone; 8] = [
    df_rig::StandardBone::LeftUpperLeg,
    df_rig::StandardBone::LeftLowerLeg,
    df_rig::StandardBone::LeftFoot,
    df_rig::StandardBone::LeftToes,
    df_rig::StandardBone::RightUpperLeg,
    df_rig::StandardBone::RightLowerLeg,
    df_rig::StandardBone::RightFoot,
    df_rig::StandardBone::RightToes,
];

/// Post-IK leg and root vertical motion tween across foot-solver handoffs
/// (`battle_stride` <-> `sole_contact`) so starting or stopping movement never flickers.
#[derive(Default, Clone, Copy)]
struct FootHandoff {
    used_stride: bool,
    last_rot: [Option<df_rig::Quat>; 8],
    last_y: Option<f32>,
    blend_from_rot: [Option<df_rig::Quat>; 8],
    blend_from_y: Option<f32>,
    blend_started_ms: Option<f64>,
}

/// A modelled figure's GPU state.
struct Drawn {
    character: String,
    falls: crate::battle_fall::Falls,
    injury: crate::animator::injury::Injury,
    stride: crate::battle_stride::Stride,
    attack_feet: crate::animator::sole_contact::AttackFeet,
    foot_handoff: FootHandoff,
    effect_ground: [f32; 3],
    elbows: df_rig::ElbowGuard,
    planted: Option<crate::battle_stride::Plant>,
    shading: crate::battle_fall::FallTint,
    hands: dropped_gear::Hands,
    carried: Option<Vec<crate::weapons::WeaponPlacement>>,
    guard: crate::weapons::GuardMotion,
    uniform: wgpu::Buffer,
    joints: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// Its placement and joints on the last frame, for its motion.
    previous: Option<(Mat4, Vec<[f32; 16]>)>,
    /// The world sphere its posed body and weapons stay in this frame (centre, radius in metres).
    reach: ([f32; 3], f32),
    visible: bool,
    /// A deliberate camera exclusion also removes the caster, unlike frustum culling.
    in_take: bool,
    /// Rigid weapon attachments bound to this figure's sockets.
    weapons: Vec<WeaponInstanceGpu>,
    /// Its own copy of its model's skin while a hold closes its fingers on a handle.
    closed: Option<ClosedSkinGpu>,
    /// Stage clock (ms) when this figure's skeleton was last posed and uploaded.
    posed_at_ms: f64,
    /// Cached ground contact shadow discs from the last pose, re-emitted on 15 Hz skip frames
    /// so bystander contact shadows never flicker.
    cached_contacts: Vec<[f32; 4]>,
}

/// A figure's own positions and normals with its fingers closed (`weapon_hold::closed_skin`):
/// its model's vertex buffers are shared by every figure of the model.
struct ClosedSkinGpu {
    closing: [Option<HandClosing>; 2],
    positions: wgpu::Buffer,
    normals: wgpu::Buffer,
}

/// One modelled figure this frame.
pub struct ModelInput<'a> {
    /// Visible hit points and maximum, after the presentation's impact gate.
    pub vitals: (i64, i64),
    /// Feed sequence and hit clock, shared with the impact flash and defender.
    pub contact: Option<(u64, f64)>,
    pub crossing: Option<crate::animator::Crossing>,
    pub attack_hit: Option<bool>,
    /// Source and signed time in seconds for a connecting melee hit.
    pub incoming_blow: Option<([f32; 3], f32)>,
    /// When the caster lets go, independently of projectile travel time.
    pub cast_release_ms: Option<f64>,
    pub side: crate::wire::Side,
    pub id: &'a str,
    /// Its art id (`sprites::SpriteManifest::art_for`), which names its built-in character.
    pub art: Option<&'a str>,
    /// Optional custom Mixamo-rigged `.glb` URL (`CombatantVisual::model_url`).
    pub model_url: Option<&'a str>,
    /// Per-combatant closed animation profile (`class_id`, `species_id`, `anim_style`).
    pub profile: AnimProfile,
    pub base: [f32; 3],
    pub heading: f32,
    pub pose: Pose,
    /// Its walk's pace while it walks.
    pub moving: Option<Pace>,
    pub travel: Option<crate::motion::Travel>,
    pub look: ModelLook,
    /// Closed SRD 5.2.1 weapon, shield, and focus loadout attached via `df-rig` sockets.
    pub loadout: Option<&'a WeaponLoadout>,
    /// Optional world-space target chest position for `BowAimSolver` during ranged shots.
    pub aim_target: Option<[f32; 3]>,
    pub target_height: Option<f32>,
    /// A passing look at a closing foe's face, separate from attack aim.
    pub watch_target: Option<[f32; 3]>,
    pub companion: Option<[f32; 3]>,
    pub duck: f32,
    pub peaceful: bool,
    /// The initiative portraits, before a character draws their loadout.
    pub introducing: bool,
    /// During introductions, start the gesture on this actor's card.
    #[allow(dead_code)]
    pub portrait_visible: bool,
}

pub struct ModelStage {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    pipeline_check: PipelineCheck,
    aa: AaPipelines,
    aa_check: PipelineCheck,
    /// The anti-aliasing asked for; drawn while the browser accepted its pipelines.
    aa_mode: AaMode,
    /// The mode last logged as `feel:aa`.
    aa_logged: Option<AaMode>,
    aa_toggle: Option<Toggle>,
    msaa_active: bool,
    msaa_hold_frames: u32,
    layer: Option<Layer>,
    /// Where the figures are on the screen this frame (`aa::screen_rect`).
    layer_rect: Option<[u32; 4]>,
    /// Unsmoothened surface at the last showcase pose, before prop fitting.
    showcase_fit: Option<Box<crate::cloth_mesh::BodyRigFrame>>,
    // Bounded to the one immutable Maren/Walk pair used by the gameplay grid.
    walk_forms: Vec<crate::cloth_mesh::BodyRigFrame>,
    /// How far an idle figure's breath runs ahead of the stage's clock (`set_breath`).
    breath_ms: f64,
    paused: bool,
    camera: wgpu::Buffer,
    pbr: PbrEnvironment,
    camera_group: wgpu::BindGroup,
    picture_layout: wgpu::BindGroupLayout,
    figure_layout: wgpu::BindGroupLayout,
    /// Shared 1-joint identity storage buffer (`[I, I]`, 128 bytes) for rigid weapon meshes.
    weapon_joints: wgpu::Buffer,
    sampler: wgpu::Sampler,
    inbox: Rc<RefCell<Inbox>>,
    shared: Option<Shared>,
    weapon_manifest: Option<WeaponManifest>,
    /// When `true` (e.g. Character Creator close-up showcase), fetch `high_poly_file` when listed.
    prefer_high_poly_weapons: bool,
    /// The art ids the battle's figures have, whose characters are loaded once the manifest is.
    wanted: BTreeSet<String>,
    /// Custom per-hero `.glb` URLs mapped to their sheet's species height (when it names a
    /// species) and size; the standing height resolves once the rig's own height is read
    /// (`models::custom_model_height_m`).
    wanted_custom: BTreeMap<String, (Option<f32>, CreatureSize)>,
    /// Starter weapon mesh ids needed by active combatants.
    wanted_weapons: BTreeSet<String>,
    characters: BTreeMap<String, Slot>,
    weapons: BTreeMap<String, WeaponSlot>,
    animators: BTreeMap<String, Animator>,
    /// The motion engine's database as its clips arrive; `None` until its index is in, and
    /// always when the manifest names none or sets `motions.driver` to `clips`.
    motions: Option<MotionLibrary>,
    /// The record ids of the database clip files asked for so far.
    motion_requests: BTreeSet<String>,
    pending_cues: Vec<PendingCue>,
    /// Each machine-driven figure's holds of the weapons in its hands, kept across frames.
    holds: BTreeMap<String, FigureHolds>,
    loadout_states: BTreeMap<String, LoadoutState>,
    drawn: BTreeMap<String, Drawn>,
    /// Each drawn figure's posed hands, chest and head this frame, and where its name plate
    /// points (`figures::label_over_head`).
    anchors: BTreeMap<String, BodyAnchors>,
    /// Each armed figure's live primary weapon anchors (grip, blade base, tip) this frame.
    weapon_anchors: BTreeMap<String, WeaponAnchors>,
    /// Live swinging blade hilt-to-tip samples for every held blade in an attack swing this frame.
    blade_swings: BTreeMap<(String, WeaponSlotKind), BladeSwingSample>,
    pub(crate) gear_impacts: Vec<dropped_gear::Impact>,
    pub(crate) body_impacts: Vec<(&'static str, [f32; 3])>,
    /// World-space centre and radius of each planted boot for the shadow atlas.
    pub(crate) contacts: Vec<[f32; 4]>,
    /// Live world-space bowstring endpoints for archers carrying an active bow.
    bowstrings: BTreeMap<String, BowstringDraw>,
    slings: Vec<crate::figures::Vertex>,
    plates: BTreeMap<String, [f32; 3]>,
    /// Each character's anchors in its own space at each resolved motion's release
    /// (`release_pose_for`), worked out once per `(character_key, motion_log_name)`.
    releases: BTreeMap<(String, String), Option<BodyAnchors>>,
    log: Vec<VfxLogEntry>,
    /// The IK library behind `df_rig`'s port that grips weapons, plants feet and guards joints.
    ik_backend: IkBackend,
    locals: Vec<Transform>,
    worlds: Vec<Mat4>,
    joints: Vec<[f32; 16]>,
    joint_bytes: Vec<u8>,
}
