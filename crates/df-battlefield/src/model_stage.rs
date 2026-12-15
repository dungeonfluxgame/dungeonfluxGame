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
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Blob, BlobPropertyBag, ColorSpaceConversion, ImageBitmap, ImageBitmapOptions, OffscreenCanvas,
    OffscreenCanvasRenderingContext2d, PremultiplyAlpha,
};
use wgpu::util::DeviceExt;

use countersplat_render::camera::Mat4 as ViewMatrix;
use countersplat_render::env::Cubemap;
use df_rig::{
    ArmSide, BowAimInput, Conventions, IkBackend, IkPose, Mat4, Picture, PictureKind, RigProfile,
    RiggedModel, RigidMesh, StandardBone, StandardClip, Transform, TwoBoneIkConfig, Vec3,
    WeaponSocket, solve_bow_aim,
};

use crate::aa::{
    self, AaMode, LAYER_CLEAR, LAYER_COLOUR, LAYER_DEPTH, LAYER_RESOLVED, LayerKind, LayerTarget,
};
use crate::animator::{
    Animator, BodyAnchors, FigureInput, Footing, Pace, aim_turn_for, body_anchors, change_entry,
    failure_entry, figure_matrix, footing, ground_lift, hip_height_m, idle_phase_ms, load_entry,
    move_pace_for, plant_standing_feet, release_hand, release_ms_for, release_pose_for,
};
use crate::camera::CameraFrame;
use crate::controls::{ControlPanel, Toggle};
use crate::dropped_gear;
use crate::fetch;
use crate::figures::{Pose, heights, label_over_head};
use crate::models::{
    AnimProfile, AnimState, CharacterEntry, ModelManifest, MotionDriver, custom_model_height_m,
    ground_base,
};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::motion_driver::{
    CueMoment, MotionFetch, MotionLibrary, MotionLog, MotionMiss, attach_entry, fit_cue,
    motion_entry,
};
use crate::pbr::PbrLightSettings;
use crate::pbr::gpu::PbrEnvironment;
use crate::post::SCENE_FORMAT;
use crate::vfx_stage::{DrawTargets, ModelLook, mip_levels, sprite_array, write_layer};
use crate::weapon_hold::{
    FigureHands, FigureHolds, HandClosing, HoldRequest, PosedRig, bow_curve, closed_skin,
    curve_nocks, finger_closing, held_bow_string,
};
use crate::weapons::{
    BladeSwingSample, BowstringDraw, LoadoutContext, LoadoutStance, SlingRoom, WeaponAnchors,
    WeaponManifest, WeaponSlotKind, WeaponUseMode, WielderBody, body_clear_frame,
    held_weapon_frame, is_blade_class, offhand_grip, posed_crown_y, resolve_loadout_placements,
    stands_on_guard, two_hand_hold, weapon_hand_pull, weapon_matrix,
};
use crate::wire::{
    CreatureSize, CueView, MODELS_MANIFEST_FILE, MotionCueView, VfxLogEntry, WEAPON_MANIFEST_FILE,
    WeaponLoadout, model_file_address, weapon_file_address,
};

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

/// What every character shares: the manifest, the bone conventions and the standard clips.
struct Shared {
    manifest: ModelManifest,
    conventions: Conventions,
    clips: BTreeMap<String, StandardClip>,
}

/// A character read and decoded, not yet on the GPU.
struct Decoded {
    model: RiggedModel,
    profile: RigProfile,
    /// The bone names its hands are measured by (`weapon_hold::FigureHands`).
    convention: df_rig::Convention,
    /// Its base colour, RGBA8, and its size.
    picture: Option<(Vec<u8>, [u32; 2])>,
    /// Its normal map and metallic-roughness picture, RGBA8 at one size.
    material: Option<(Vec<u8>, Vec<u8>, [u32; 2])>,
    footing: Footing,
}

/// A rigid weapon `.glb` read and decoded, not yet on the GPU.
struct DecodedWeapon {
    mesh: RigidMesh,
    picture: Option<(Vec<u8>, [u32; 2])>,
    material: Option<(Vec<u8>, Vec<u8>, [u32; 2])>,
}

/// Loads finished since the last frame.
#[derive(Default)]
struct Inbox {
    /// Whether the browser accepted the figures' shader and pipeline, or why not.
    pipeline: Option<Result<(), String>>,
    /// Whether it accepted the anti-aliasing pipelines (`AaPipelines`), or why not.
    aa_pipelines: Option<Result<(), String>>,
    shared: Option<Result<Shared, String>>,
    /// Optional weapon library manifest (`assets/battle/weapons/manifest.json`).
    weapon_manifest: Option<Result<WeaponManifest, String>>,
    /// Each character with its load, or why it failed, and how long it took.
    characters: Vec<(String, Result<Decoded, String>, f64)>,
    /// Each starter weapon mesh with its load, or why it failed, and how long it took.
    weapons: Vec<(String, Result<DecodedWeapon, String>, f64)>,
    /// The motion database's index file, or why it failed.
    motion_index: Option<Result<Vec<u8>, String>>,
    /// Each fetched clip file of the motion database by its record id, or why it failed.
    motion_clips: Vec<(String, Result<Vec<u8>, String>)>,
}

/// How a figure is drawn as a model, for a cue: its art id and custom model URL, and its
/// animation profile.
pub type CueFigure<'a> = ((Option<&'a str>, Option<&'a str>), &'a AnimProfile);

/// A cued move waiting for its clips: the machine plays it if they arrive before its moment,
/// else the figure acts as before cues.
struct PendingCue {
    figure: String,
    cue: MotionCueView,
    moment: CueMoment,
}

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

impl Drawn {
    fn fit_fingers(
        &mut self,
        device: &wgpu::Device,
        character: &Character,
        closing: [Option<HandClosing>; 2],
    ) {
        if self
            .closed
            .as_ref()
            .map_or([None; 2], |closed| closed.closing)
            != closing
        {
            let mesh = &character.model.mesh;
            self.closed = closed_skin(mesh, &character.hands, &closing).map(|skin| {
                let stream = |label, rows: &[[f32; 3]]| {
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some(label),
                        contents: &rows
                            .as_flattened()
                            .iter()
                            .flat_map(|value| value.to_le_bytes())
                            .collect::<Vec<u8>>(),
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                };
                ClosedSkinGpu {
                    closing,
                    positions: stream("battlefield model closed positions", &skin.positions),
                    normals: stream("battlefield model closed normals", &skin.normals),
                }
            });
        }
    }
}

/// A figure's own positions and normals with its fingers closed (`weapon_hold::closed_skin`):
/// its model's vertex buffers are shared by every figure of the model.
struct ClosedSkinGpu {
    closing: [Option<HandClosing>; 2],
    positions: wgpu::Buffer,
    normals: wgpu::Buffer,
}

/// Prefix separating dynamic per-hero `.glb` URLs from built-in manifest character ids.
const CUSTOM_MODEL_KEY_PREFIX: &str = "url:";
/// Default bone convention used for custom hero `.glb` models rigged via Meshy Mixamo.
const CUSTOM_MODEL_CONVENTION: &str = "mixamo";

fn custom_model_key(url: &str) -> String {
    format!("{CUSTOM_MODEL_KEY_PREFIX}{url}")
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

/// Whether the browser accepted the figures' pipeline. Until it has, no figure is drawn as its
/// model: drawing with an invalid pipeline invalidates the whole frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PipelineCheck {
    Pending,
    Valid,
    Invalid,
}

/// The anti-aliased figures' pipelines (`aa`): shaded into the four-sample layer, their depth and
/// velocity one sample a pixel, and the resolved layer laid over the scene.
struct AaPipelines {
    layer: wgpu::RenderPipeline,
    motion: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    scene_depth_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
}

/// The figures' layer at one size (`aa::LAYER_COLOUR`, `LAYER_DEPTH`, `LAYER_RESOLVED`).
struct Layer {
    size: [u32; 2],
    scene_depth: wgpu::TextureView,
    colour: wgpu::TextureView,
    depth: wgpu::TextureView,
    resolved: wgpu::TextureView,
    composite_group: wgpu::BindGroup,
    scene_depth_group: wgpu::BindGroup,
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

impl ModelStage {
    /// The stage, starting to read the manifest, the conventions and the clips.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::with_previews(device, queue, false)
    }

    pub fn with_previews(device: &wgpu::Device, queue: &wgpu::Queue, previews: bool) -> Self {
        let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let pbr = PbrEnvironment::new(device, queue);
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield models camera"),
            entries: &[
                buffer(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let picture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield model pictures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let figure_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield model figure"),
            entries: &[
                buffer(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer(
                    1,
                    wgpu::ShaderStages::VERTEX,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
            ],
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield models camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield models camera"),
            layout: &camera_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: pbr.uniform_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pbr.cubemap_view()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(pbr.sampler()),
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("battlefield model pictures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: ANISOTROPY,
            ..Default::default()
        });
        // The browser checks the shader itself and may refuse what naga accepted; its error is
        // caught here so the figures stay sprites instead of the page going black.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield models shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield models pipeline"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(&picture_layout),
                Some(&figure_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = skinned_pipeline(
            device,
            &shader,
            &layout,
            "fs_model",
            &[written(SCENE_FORMAT), written(VELOCITY_FORMAT)],
            1,
        );
        let checked = scope.pop();
        // Refused anti-aliasing pipelines leave the figures drawn one sample a pixel.
        let aa_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let aa = aa_pipelines(
            device,
            &shader,
            [&camera_layout, &picture_layout, &figure_layout],
        );
        let aa_checked = aa_scope.pop();
        let inbox = Rc::new(RefCell::new(Inbox::default()));
        let checked_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let pipeline = match checked.await {
                None => Ok(()),
                Some(error) => Err(error.to_string()),
            };
            let aa_pipelines = match aa_checked.await {
                None => Ok(()),
                Some(error) => Err(error.to_string()),
            };
            let mut inbox = checked_inbox.borrow_mut();
            inbox.pipeline = Some(pipeline);
            inbox.aa_pipelines = Some(aa_pipelines);
        });
        let shared_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let shared = load_shared(previews).await;
            shared_inbox.borrow_mut().shared = Some(shared);
        });
        let weapon_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let manifest = load_weapon_manifest().await;
            weapon_inbox.borrow_mut().weapon_manifest = Some(manifest);
        });
        let mut identity_joints = Vec::with_capacity(128);
        for value in Mat4::IDENTITY.0.iter().chain(&Mat4::IDENTITY.0) {
            identity_joints.extend_from_slice(&value.to_le_bytes());
        }
        let weapon_joints = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("battlefield weapon identity joints"),
            contents: &identity_joints,
            usage: wgpu::BufferUsages::STORAGE,
        });
        Self {
            device: device.clone(),
            pipeline,
            pipeline_check: PipelineCheck::Pending,
            aa,
            aa_check: PipelineCheck::Pending,
            aa_mode: AaMode::default(),
            aa_logged: None,
            aa_toggle: None,
            msaa_active: true,
            msaa_hold_frames: 30,
            layer: None,
            layer_rect: None,
            showcase_fit: None,
            walk_forms: Vec::new(),
            breath_ms: 0.0,
            paused: false,
            camera,
            pbr,
            camera_group,
            picture_layout,
            figure_layout,
            weapon_joints,
            sampler,
            inbox,
            shared: None,
            weapon_manifest: None,
            prefer_high_poly_weapons: false,
            wanted: BTreeSet::new(),
            wanted_custom: BTreeMap::new(),
            wanted_weapons: BTreeSet::new(),
            characters: BTreeMap::new(),
            weapons: BTreeMap::new(),
            animators: BTreeMap::new(),
            motions: None,
            motion_requests: BTreeSet::new(),
            pending_cues: Vec::new(),
            holds: BTreeMap::new(),
            loadout_states: BTreeMap::new(),
            drawn: BTreeMap::new(),
            anchors: BTreeMap::new(),
            weapon_anchors: BTreeMap::new(),
            blade_swings: BTreeMap::new(),
            gear_impacts: Vec::new(),
            body_impacts: Vec::new(),
            contacts: Vec::new(),
            bowstrings: BTreeMap::new(),
            slings: Vec::new(),
            plates: BTreeMap::new(),
            releases: BTreeMap::new(),
            log: Vec::new(),
            ik_backend: IkBackend::default(),
            locals: Vec::new(),
            worlds: Vec::new(),
            joints: Vec::new(),
            joint_bytes: Vec::new(),
        }
    }

    /// A battle figure has art `art`: its character's model is loaded, once the manifest is.
    pub fn want(&mut self, art: &str) {
        if self.wanted.insert(art.to_owned()) {
            self.request();
        }
    }

    /// A battle figure carries a custom Mixamo-rigged `.glb` at `url`: fetches and rigs it once
    /// the shared conventions table is ready, standing it at its species' height, else its own
    /// authored height (`models::custom_model_height_m`).
    pub fn want_custom_model(&mut self, url: &str, species_id: Option<&str>, size: CreatureSize) {
        let species_m = species_id.and_then(|species| heights().species_m(species, size));
        let is_new = !self.wanted_custom.contains_key(url);
        self.wanted_custom.insert(url.to_owned(), (species_m, size));
        if is_new {
            self.request();
        }
    }

    /// Starts loading each wanted built-in character and custom hero `.glb` not yet asked for.
    fn request(&mut self) {
        let Some(shared) = &self.shared else {
            return;
        };
        for art in &self.wanted {
            let Some(character) = shared.manifest.character_for_art(art) else {
                continue;
            };
            if self.characters.contains_key(character) {
                continue;
            }
            let Some(entry) = shared.manifest.characters.get(character).cloned() else {
                continue;
            };
            self.characters.insert(character.to_owned(), Slot::Loading);
            let convention = shared.conventions.get(&entry.convention).cloned();
            let inbox = Rc::clone(&self.inbox);
            let character = character.to_owned();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = match convention {
                    Ok(convention) => {
                        let address = model_file_address(&entry.model);
                        load_glb(&address, &convention).await
                    }
                    Err(error) => Err(error.to_string()),
                };
                let load_ms = clock_ms() - started_ms;
                inbox
                    .borrow_mut()
                    .characters
                    .push((character, loaded, load_ms));
            });
        }
        for url in self.wanted_custom.keys() {
            let key = custom_model_key(url);
            if self.characters.contains_key(&key) {
                continue;
            }
            self.characters.insert(key.clone(), Slot::Loading);
            let convention = shared.conventions.get(CUSTOM_MODEL_CONVENTION).cloned();
            let inbox = Rc::clone(&self.inbox);
            let address = url.clone();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = match convention {
                    Ok(convention) => load_glb(&address, &convention).await,
                    Err(error) => Err(error.to_string()),
                };
                let load_ms = clock_ms() - started_ms;
                inbox.borrow_mut().characters.push((key, loaded, load_ms));
            });
        }
    }

    /// Takes the motion database's index and the clip files fetched since the last frame.
    fn receive_motions(&mut self, now_ms: f64) {
        let (index, clips) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                inbox.motion_index.take(),
                std::mem::take(&mut inbox.motion_clips),
            )
        };
        match index.map(|index| index.and_then(|json| MotionLibrary::from_index(&json))) {
            Some(Ok(library)) => {
                self.request_motions(library.startup_files());
                self.motions = Some(library);
            }
            Some(Err(error)) => self.log.push(failure_entry("motions", &error, now_ms)),
            None => {}
        }
        for (id, clip) in clips {
            let taken = clip.and_then(|clip| match &mut self.motions {
                Some(library) => library.insert(&id, &clip),
                None => Ok(()),
            });
            if let Err(error) = taken {
                self.log
                    .push(failure_entry(&format!("motion:{id}"), &error, now_ms));
            }
        }
    }

    /// Fetches the database clip `files` not asked for yet.
    fn request_motions(&mut self, files: Vec<MotionFetch>) {
        for file in files {
            if !self.motion_requests.insert(file.id.clone()) {
                continue;
            }
            let address = model_file_address(&file.file);
            let inbox = Rc::clone(&self.inbox);
            spawn_local(async move {
                let clip = fetch::bytes(&address)
                    .await
                    .map_err(|error| error.to_string());
                inbox.borrow_mut().motion_clips.push((file.id, clip));
            });
        }
    }

    /// Figure `id` plays cued move `cue` (`wire::MotionCueView`) in place of the act `moment`
    /// names, at the act's own moment: on its motion machine when the figure has one and the
    /// move's clips arrive in time, else as the act itself, exactly as with no cue. A stop cue
    /// ends the figure's looping move. A figure not drawn as its model (`target` is `None`, or
    /// its model is not in) plays nothing; the cue is logged `no_machine`, so every cue the
    /// host sends leaves a line.
    // TODO(DEV-12): browser test of the motion engine: the index and a figure's clips are fetched
    // once, a cue waits for its clips and falls back to its act at its moment.
    /// Triggers a manual action animation (`AnimState::Melee`, `AnimState::Parry`, etc.) on `id`.
    pub fn trigger_act(&mut self, id: &str, state: AnimState, now_ms: f64) {
        if let Some(animator) = self.animators.get_mut(id) {
            animator.act(state, now_ms);
        }
    }

    /// Sets whether `id` should hold a crouched combat stance.
    pub fn set_crouching(&mut self, id: &str, crouching: bool) {
        if let Some(animator) = self.animators.get_mut(id) {
            animator.set_crouching(crouching);
        }
    }

    /// Whether `id` is currently playing a full-body action clip (attack, parry, cast, etc.).
    pub fn is_acting(&self, id: &str, now_ms: f64) -> bool {
        self.animators
            .get(id)
            .is_some_and(|animator| animator.is_acting(now_ms))
    }

    pub fn cue_for(
        &mut self,
        id: &str,
        target: Option<CueFigure<'_>>,
        cue: &MotionCueView,
        moment: CueMoment,
    ) {
        let ready = target.filter(|((art, model_url), _)| self.is_ready_for(*art, *model_url));
        let key = ready.and_then(|((art, model_url), profile)| {
            Some((self.character_key(art, model_url)?, profile))
        });
        let (Some((key, profile)), Some(shared)) = (key, &self.shared) else {
            self.log_unplayed(id, cue, moment.at_ms);
            return;
        };
        let effective = self.effective_profile(&key, profile);
        let animator = self.animators.entry(id.to_owned()).or_insert_with(|| {
            Animator::with_profile(&shared.manifest, effective.clone(), moment.at_ms)
        });
        animator.set_profile(&shared.manifest, effective.clone(), moment.at_ms);
        if cue.stop {
            animator.stop_cue(cue.id, moment.at_ms + f64::from(cue.delay_ms));
            return;
        }
        let act_release_ms = moment
            .fallback
            .map(|(state, variant)| release_ms_for(&shared.manifest, &effective, state, variant));
        let mut fitted = cue.clone();
        if let Some(Some(equipped)) = animator.engine_weapon() {
            crate::motion_driver::fit_grip_class(&mut fitted, equipped);
        }
        let pending = PendingCue {
            figure: id.to_owned(),
            cue: fitted,
            moment: CueMoment {
                act_release_ms,
                ..moment
            },
        };
        let now_ms = moment.now_ms;
        if let Some(waiting) = self.settle_cue(pending, now_ms) {
            self.pending_cues.push(waiting);
        }
    }

    /// Logs `cue` of figure `id`, which no machine plays, at `at_ms`.
    fn log_unplayed(&mut self, id: &str, cue: &MotionCueView, at_ms: f64) {
        let key = cue.motion.as_deref().unwrap_or("stop");
        let log = MotionLog::clips(cue.id, key, cue.variation, at_ms, "no_machine");
        self.log.push(motion_entry(id, &log));
    }

    /// Gives `pending` to its figure's machine when its clips are in, or to the manifest's
    /// clips when the machine cannot play it; returns it while it can still wait.
    fn settle_cue(&mut self, pending: PendingCue, now_ms: f64) -> Option<PendingCue> {
        let (cue, moment) = (&pending.cue, &pending.moment);
        let Some(animator) = self.animators.get_mut(&pending.figure) else {
            // The figure left the stage while its cue waited.
            self.log_unplayed(&pending.figure, cue, moment.at_ms);
            return None;
        };
        // The act it replaces starts at the figure's moment, so the wait ends there.
        // Non-fallback cues (dodge, disengage, chants) get a short fetch grace window so
        // first-use clips finish loading instead of dropping on frame 0.
        let grace_ms = if moment.fallback.is_none() { 450.0 } else { 0.0 };
        let delay_ms = moment
            .fallback
            .map_or(f64::from(cue.delay_ms).max(grace_ms), |_| 0.0);
        let waits = now_ms < moment.at_ms + delay_ms;
        let (why, missing) = match &self.motions {
            None => ("no_machine", Vec::new()),
            Some(_) if animator.engine_weapon().is_none() => ("no_machine", Vec::new()),
            Some(library) => match library.resolve(cue) {
                // The live machine yields to the fitted reaction, physics and
                // recovery as one continuous condition change.
                Ok(resolved) if resolved.kind == df_anim::MotionKind::Down => {
                    if let Some(state) = self.drawn.get_mut(&pending.figure)
                        && state.falls.cue(&resolved.key, cue.variation)
                    {
                        let mut log = MotionLog::clips(
                            cue.id,
                            &resolved.key,
                            cue.variation,
                            moment.at_ms,
                            "physical",
                        );
                        log.driver = crate::motion_driver::MotionDriverKind::Ragdoll;
                        animator.cue_clips(log, None);
                        return None;
                    }
                    ("fall", Vec::new())
                }
                Ok(resolved) => {
                    let moment = CueMoment { now_ms, ..*moment };
                    animator.cue(fit_cue(cue, resolved, &moment));
                    return None;
                }
                Err(MotionMiss::NotLoaded(files)) => ("not_loaded", files),
                Err(MotionMiss::Unplayable(why)) => (why, Vec::new()),
            },
        };
        let can_wait =
            waits && self.motions.is_some() && matches!(why, "no_machine" | "not_loaded");
        if !can_wait {
            let key = cue.motion.as_deref().unwrap_or_default();
            let log = MotionLog::clips(cue.id, key, cue.variation, moment.at_ms, why);
            animator.cue_clips(log, moment.fallback);
        }
        self.request_motions(missing);
        can_wait.then_some(pending)
    }

    /// Takes the loads finished since the last frame at `now_ms`, putting characters and starter
    /// weapons on the GPU.
    pub fn receive(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, now_ms: f64) {
        let (pipeline, aa_pipelines, shared, weapon_manifest, characters, weapons) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                inbox.pipeline.take(),
                inbox.aa_pipelines.take(),
                inbox.shared.take(),
                inbox.weapon_manifest.take(),
                std::mem::take(&mut inbox.characters),
                std::mem::take(&mut inbox.weapons),
            )
        };
        self.receive_motions(now_ms);
        match aa_pipelines {
            Some(Ok(())) => self.aa_check = PipelineCheck::Valid,
            Some(Err(error)) => {
                self.aa_check = PipelineCheck::Invalid;
                self.log.push(failure_entry("aa", &error, now_ms));
            }
            None => {}
        }
        match pipeline {
            Some(Ok(())) => self.pipeline_check = PipelineCheck::Valid,
            Some(Err(error)) => {
                self.pipeline_check = PipelineCheck::Invalid;
                self.log.push(failure_entry("pipeline", &error, now_ms));
            }
            None => {}
        }
        match shared {
            Some(Ok(shared)) => {
                // The motion engine's index is fetched once; its clips as figures need them.
                if let Some(motions) = &shared.manifest.motions
                    && motions.driver == MotionDriver::Engine
                {
                    let address = model_file_address(&motions.index);
                    let inbox = Rc::clone(&self.inbox);
                    spawn_local(async move {
                        let index = fetch::bytes(&address)
                            .await
                            .map_err(|error| error.to_string());
                        inbox.borrow_mut().motion_index = Some(index);
                    });
                }
                self.shared = Some(shared);
                self.request();
            }
            Some(Err(error)) => self.log.push(failure_entry("manifest", &error, now_ms)),
            None => {}
        }
        match weapon_manifest {
            Some(Ok(manifest)) => {
                self.weapon_manifest = Some(manifest);
                self.request_weapons();
            }
            Some(Err(error)) => {
                self.log
                    .push(failure_entry("weapons_manifest", &error, now_ms));
            }
            None => {}
        }
        for (mesh_id, loaded, load_ms) in weapons {
            let slot = match loaded {
                Ok(mut decoded) => {
                    if let Some(entry) = self
                        .weapon_manifest
                        .as_ref()
                        .and_then(|m| m.meshes.get(&mesh_id))
                        && entry.meta.class == df_rig::WeaponClass::Bow
                    {
                        // Girth trims mesh thickness but also flattens the authored
                        // curve. Restore the silhouette on both GPU LODs, including
                        // their tangent frames, before deriving any prop contacts.
                        let mesh = &mut decoded.mesh;
                        let bend = bow_curve(entry.meta.length_m, entry.girth.unwrap_or([1.; 2]));
                        for ((p, n), t) in mesh
                            .positions
                            .iter_mut()
                            .zip(&mut mesh.normals)
                            .zip(&mut mesh.tangents)
                        {
                            let slope = 2. * bend * p[1];
                            p[2] -= bend * p[1] * p[1];
                            n[1] += slope * n[2];
                            t[2] -= slope * t[1];
                            if let Some(unit) = Vec3::from_array(*n).normalized() {
                                *n = unit.to_array();
                            }
                            if let Some(unit) = Vec3::new(t[0], t[1], t[2]).normalized() {
                                [t[0], t[1], t[2]] = unit.to_array();
                            }
                        }
                    }
                    if mesh_id == "scimitar" {
                        // Fitting the handle to a small hand otherwise makes the
                        // broad face nearly disappear in profile. Open up the
                        // middle of the silhouette without moving the ends.
                        let mesh = &mut decoded.mesh;
                        for ((p, n), t) in mesh
                            .positions
                            .iter_mut()
                            .zip(&mut mesh.normals)
                            .zip(&mut mesh.tangents)
                        {
                            let u = ((p[1] - 0.1075) / 0.558).clamp(0., 1.);
                            let s = 4. * u * (1. - u);
                            let width = 1. + 0.86 * s * s;
                            let slope = 8. * s * (1. - 2. * u) * (0.86 * p[2] + 0.032) / 0.558;
                            p[2] = p[2] * width + 0.032 * s * s;
                            n[2] /= width;
                            n[1] -= slope * n[2];
                            t[2] = width * t[2] + slope * t[1];
                            if let Some(unit) = Vec3::from_array(*n).normalized() {
                                *n = unit.to_array();
                            }
                            if let Some(unit) = Vec3::new(t[0], t[1], t[2]).normalized() {
                                [t[0], t[1], t[2]] = unit.to_array();
                            }
                        }
                    }
                    self.log
                        .push(load_entry(&format!("weapon:{mesh_id}"), 1, now_ms, load_ms));
                    let edge = self
                        .weapon_manifest
                        .as_ref()
                        .and_then(|m| m.meshes.get(&mesh_id))
                        .and_then(|entry| {
                            crate::weapons::haft_edge(&entry.meta, &decoded.mesh.positions)
                        });
                    WeaponSlot::Ready(Box::new(self.upload_weapon(device, queue, decoded, edge)))
                }
                Err(error) => {
                    self.log
                        .push(failure_entry(&format!("weapon:{mesh_id}"), &error, now_ms));
                    WeaponSlot::Failed
                }
            };
            self.weapons.insert(mesh_id, slot);
        }
        for (character, loaded, load_ms) in characters {
            let slot = match (loaded, &self.shared) {
                (Ok(decoded), Some(shared)) => {
                    let height_m =
                        if let Some(url) = character.strip_prefix(CUSTOM_MODEL_KEY_PREFIX) {
                            self.wanted_custom.get(url).map_or(
                                decoded.footing.height,
                                |&(species_m, size)| {
                                    custom_model_height_m(
                                        species_m,
                                        size,
                                        heights().size_m(size),
                                        decoded.footing.height,
                                    )
                                },
                            )
                        } else {
                            shared
                                .manifest
                                .characters
                                .get(&character)
                                .and_then(CharacterEntry::height_m)
                                .unwrap_or(decoded.footing.height)
                        };
                    self.log.push(load_entry(
                        &character,
                        decoded.profile.matched_bones(),
                        now_ms,
                        load_ms,
                    ));
                    Slot::Ready(Box::new(self.upload(device, queue, decoded, height_m)))
                }
                (Ok(_), None) => Slot::Failed,
                (Err(error), _) => {
                    self.log.push(failure_entry(&character, &error, now_ms));
                    Slot::Failed
                }
            };
            self.characters.insert(character, slot);
        }
    }

    /// Puts `decoded` on the GPU, scaled to stand `height_m` tall.
    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        decoded: Decoded,
        height_m: f32,
    ) -> Character {
        let mesh = &decoded.model.mesh;
        let vertex = |label: &str, bytes: Vec<u8>| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: &bytes,
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        let floats = |rows: &[f32]| rows.iter().flat_map(|value| value.to_le_bytes()).collect();
        let vertices = [
            vertex(
                "battlefield model positions",
                floats(mesh.positions.as_flattened()),
            ),
            vertex(
                "battlefield model normals",
                floats(mesh.normals.as_flattened()),
            ),
            vertex(
                "battlefield model tangents",
                floats(mesh.tangents.as_flattened()),
            ),
            vertex("battlefield model uvs", floats(mesh.uvs.as_flattened())),
            vertex(
                "battlefield model joints",
                mesh.joints
                    .as_flattened()
                    .iter()
                    .flat_map(|joint| joint.to_le_bytes())
                    .collect(),
            ),
            vertex(
                "battlefield model weights",
                floats(mesh.weights.as_flattened()),
            ),
        ];
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("battlefield model indices"),
            contents: &mesh
                .indices
                .iter()
                .flat_map(|index| index.to_le_bytes())
                .collect::<Vec<u8>>(),
            usage: wgpu::BufferUsages::INDEX,
        });
        // A model without a base colour picture is drawn in its base colour factor alone.
        let (rgba, size) = match &decoded.picture {
            Some((rgba, size)) => (rgba.as_slice(), *size),
            None => (&[255_u8; 4][..], [1, 1]),
        };
        let texture = sprite_array(device, size, 1);
        write_layer(queue, &texture, size, 0, rgba);
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        // The normal map and roughness are data, not colour: kept linear.
        let (normal, roughness, material_size) = match &decoded.material {
            Some((normal, roughness, size)) => (normal.as_slice(), roughness.as_slice(), *size),
            None => (&FLAT_NORMAL[..], &PLAIN_ROUGHNESS[..], [1, 1]),
        };
        let material = linear_array(device, material_size, 2);
        write_layer(queue, &material, material_size, 0, normal);
        write_layer(queue, &material, material_size, 1, roughness);
        let material_view = material.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let pictures = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield model pictures"),
            layout: &self.picture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&material_view),
                },
            ],
        });
        let scale = height_m / decoded.footing.height.max(1e-3);
        Character {
            hip_height_m: hip_height_m(&decoded.profile, &decoded.footing, height_m),
            hands: FigureHands::measure(
                &decoded.model,
                &decoded.profile,
                &decoded.convention,
                scale,
            ),
            base_colour_factor: mesh.base_colour_factor,
            pbr_factors: [
                mesh.metallic_factor,
                mesh.roughness_factor,
                mesh.normal_scale,
                mesh.occlusion_strength,
            ],
            emissive_factor: mesh.emissive_factor,
            index_count: mesh.indices.len() as u32,
            model: decoded.model,
            profile: decoded.profile,
            footing: decoded.footing,
            scale,
            vertices,
            indices,
            pictures,
        }
    }

    /// Selects whether to stream High-Poly hero weapon GLBs (`high/<id>.glb`, ~48k tris / 2K PBR)
    /// when listed in the manifest, or Low-Poly battle LODs (`<id>.glb`, ~5.5k tris / 1K PBR).
    pub fn set_prefer_high_poly_weapons(&mut self, prefer_high: bool) {
        if self.prefer_high_poly_weapons == prefer_high {
            return;
        }
        self.prefer_high_poly_weapons = prefer_high;
        self.weapons.clear();
        self.request_weapons();
    }

    /// Starts loading every wanted starter weapon mesh listed in [`Self::weapon_manifest`].
    fn request_weapons(&mut self) {
        let Some(manifest) = &self.weapon_manifest else {
            return;
        };
        for mesh_id in &self.wanted_weapons {
            if self.weapons.contains_key(mesh_id) {
                continue;
            }
            let Some(entry) = manifest.meshes.get(mesh_id) else {
                continue;
            };
            self.weapons.insert(mesh_id.clone(), WeaponSlot::Loading);
            let file = if self.prefer_high_poly_weapons {
                entry.high_poly_file.as_deref().unwrap_or(&entry.file)
            } else {
                &entry.file
            };
            let address = weapon_file_address(file);
            let inbox = Rc::clone(&self.inbox);
            let id = mesh_id.clone();
            spawn_local(async move {
                let started_ms = clock_ms();
                let loaded = load_weapon_glb(&address).await;
                let load_ms = clock_ms() - started_ms;
                inbox.borrow_mut().weapons.push((id, loaded, load_ms));
            });
        }
    }

    /// Uploads a decoded rigid weapon `.glb` onto the GPU using `model.wgsl`'s 6-stream layout
    /// with constant identity skinning (`joints = [0, 0, 0, 0]`, `weights = [1, 0, 0, 0]`).
    fn upload_weapon(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        decoded: DecodedWeapon,
        haft_edge: Option<[f32; 3]>,
    ) -> WeaponMeshGpu {
        let mesh = &decoded.mesh;
        let vertex = |label: &str, bytes: Vec<u8>| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: &bytes,
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        let floats = |rows: &[f32]| rows.iter().flat_map(|value| value.to_le_bytes()).collect();
        let count = mesh.positions.len();
        let joints_bytes = vec![0_u8; count * 8];
        let mut weights_bytes = Vec::with_capacity(count * 16);
        for _ in 0..count {
            for value in [1.0_f32, 0.0, 0.0, 0.0] {
                weights_bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        let vertices = [
            vertex(
                "battlefield weapon positions",
                floats(mesh.positions.as_flattened()),
            ),
            vertex(
                "battlefield weapon normals",
                floats(mesh.normals.as_flattened()),
            ),
            vertex(
                "battlefield weapon tangents",
                floats(mesh.tangents.as_flattened()),
            ),
            vertex("battlefield weapon uvs", floats(mesh.uvs.as_flattened())),
            vertex("battlefield weapon joints", joints_bytes),
            vertex("battlefield weapon weights", weights_bytes),
        ];
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("battlefield weapon indices"),
            contents: &mesh
                .indices
                .iter()
                .flat_map(|index| index.to_le_bytes())
                .collect::<Vec<u8>>(),
            usage: wgpu::BufferUsages::INDEX,
        });
        let (rgba, size) = match &decoded.picture {
            Some((rgba, size)) => (rgba.as_slice(), *size),
            None => (&[255_u8; 4][..], [1, 1]),
        };
        let texture = sprite_array(device, size, 1);
        write_layer(queue, &texture, size, 0, rgba);
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let (normal, roughness, material_size) = match &decoded.material {
            Some((normal, roughness, size)) => (normal.as_slice(), roughness.as_slice(), *size),
            None => (&FLAT_NORMAL[..], &PLAIN_ROUGHNESS[..], [1, 1]),
        };
        let material = linear_array(device, material_size, 2);
        write_layer(queue, &material, material_size, 0, normal);
        write_layer(queue, &material, material_size, 1, roughness);
        let material_view = material.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let pictures = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield weapon pictures"),
            layout: &self.picture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&material_view),
                },
            ],
        });
        WeaponMeshGpu {
            haft_bounds: haft_edge
                .map(|_| crate::weapon_hold::HaftBounds::measure(&mesh.positions)),
            haft_edge,
            shape: dropped_gear::Shape::new(&mesh.positions),
            prop_profile: crate::cloth_mesh::props::PropProfile::new(
                &mesh.positions,
                &mesh.indices,
            ),
            base_colour_factor: mesh.base_colour_factor,
            pbr_factors: [
                mesh.metallic_factor,
                mesh.roughness_factor,
                mesh.normal_scale,
                mesh.occlusion_strength,
            ],
            emissive_factor: mesh.emissive_factor,
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            pictures,
        }
    }

    /// Apply the blast to every damaged body at its own contact, radially
    /// from the blast centre. An actor at the centre falls away from the caster.
    pub fn blast_contact(
        &mut self,
        id: &str,
        origin: [f32; 3],
        caster: Option<[f32; 3]>,
        at_ms: f64,
    ) {
        if let Some(target) = self.drawn.get_mut(id) {
            target.falls.blast(origin, caster, at_ms);
        }
    }

    /// Updates a combatant's active weapon stance and aim target when a feed cue arrives.
    pub fn note_cue(
        &mut self,
        actor_id: &str,
        cue: &CueView,
        target_id: Option<&str>,
        at_ms: f64,
        action: bool,
        missed: bool,
    ) {
        use crate::wire::CueKind;
        if matches!(cue.kind, CueKind::Melee | CueKind::Ranged)
            && !missed
            && let Some(source) = self.anchors.get(actor_id)
            && let Some(target) = target_id.and_then(|id| self.drawn.get_mut(id))
        {
            target.falls.impact(source.chest, cue.heavy, at_ms);
        }
        // Damage, buffs and follow-up feature cues can share the actor without
        // asking them to change what is in their hands during a roll.
        if !action {
            return;
        }
        let entry = self
            .loadout_states
            .entry(actor_id.to_owned())
            .or_insert(LoadoutState {
                equipment: Default::default(),
                stance: LoadoutStance::Melee,
                active_attack_id: None,
                step_target: None,
                punch: None,
                missed: false,
            });
        entry.stance = LoadoutStance::from_cue(cue, entry.stance);
        entry.active_attack_id.clone_from(&cue.attack);
        entry.step_target = None;
        entry.punch = None;
        entry.missed = missed;
    }

    /// The live world-space VFX anchors (grip, blade base, tip) of `id`'s primary active weapon.
    pub fn weapon_anchors(&self, id: &str) -> Option<WeaponAnchors> {
        self.weapon_anchors.get(id).copied()
    }

    /// Live swinging blade hilt-to-tip samples for every held blade in an attack swing this frame.
    pub fn blade_swings(&self) -> &BTreeMap<(String, WeaponSlotKind), BladeSwingSample> {
        &self.blade_swings
    }

    /// Live bowstring world-space endpoints for all archers holding a bow.
    pub fn bowstrings(&self) -> &BTreeMap<String, BowstringDraw> {
        &self.bowstrings
    }

    pub fn effect_ground(&self, id: &str) -> Option<[f32; 3]> {
        Some(self.drawn.get(id)?.effect_ground)
    }

    pub fn planted(&self, id: &str) -> Option<crate::battle_stride::Plant> {
        self.drawn.get(id)?.planted
    }

    pub fn slings(&self) -> &[crate::figures::Vertex] {
        &self.slings
    }

    pub fn watching(&self, id: &str) -> bool {
        self.animators.get(id).is_none_or(Animator::watching)
    }

    /// Restarting a fight can reuse actor ids. Forget the previous targets and holds.
    pub fn reset_aim(&mut self) {
        // The draw slots also own ragdolls and detached props. A replay can
        // reuse every actor id and begin with a different set of survivors.
        self.drawn.clear();
        self.gear_impacts.clear();
        self.body_impacts.clear();
        self.weapon_anchors.clear();
        self.blade_swings.clear();
        self.loadout_states.clear();
        self.animators.clear();
        self.holds.clear();
        self.anchors.clear();
    }

    /// Resolves the character slot key for a built-in `art` or custom `model_url`.
    fn character_key(&self, art: Option<&str>, model_url: Option<&str>) -> Option<String> {
        if let Some(url) = model_url {
            return Some(custom_model_key(url));
        }
        let art = art?;
        self.shared
            .as_ref()?
            .manifest
            .character_for_art(art)
            .map(ToOwned::to_owned)
    }

    /// Enriches `profile` with a built-in character's manifest species when `species_id` is unset.
    fn effective_profile(&self, character_key: &str, profile: &AnimProfile) -> AnimProfile {
        if profile.species_id.is_some() {
            return profile.clone();
        }
        self.shared
            .as_ref()
            .and_then(|shared| shared.manifest.characters.get(character_key))
            .and_then(|entry| entry.species.as_deref())
            .map_or_else(
                || profile.clone(),
                |species| profile.with_species_fallback(species),
            )
    }

    /// The character standing for built-in `art` or custom `model_url`, once ready on the GPU.
    fn ready_for(&self, art: Option<&str>, model_url: Option<&str>) -> Option<&Character> {
        if self.pipeline_check != PipelineCheck::Valid {
            return None;
        }
        let key = self.character_key(art, model_url)?;
        match self.characters.get(&key)? {
            Slot::Ready(character) => Some(character),
            Slot::Loading | Slot::Failed => None,
        }
    }

    /// Whether a figure with built-in `art` or custom `model_url` is drawn as its 3D model.
    pub fn is_ready_for(&self, art: Option<&str>, model_url: Option<&str>) -> bool {
        self.ready_for(art, model_url).is_some()
    }

    /// How tall a figure with built-in `art` or custom `model_url` stands, in metres; `None`
    /// until its model is ready.
    pub fn height_m_for(&self, art: Option<&str>, model_url: Option<&str>) -> Option<f32> {
        self.ready_for(art, model_url)
            .map(|character| character.footing.height * character.scale)
    }

    /// How a figure walks a move of `squares` squares `square_m` wide under `profile`; `None`
    /// until its model is ready.
    pub fn pace_for(
        &self,
        art: Option<&str>,
        model_url: Option<&str>,
        profile: &AnimProfile,
        squares: usize,
        square_m: f32,
    ) -> Option<Pace> {
        let shared = self.shared.as_ref()?;
        let key = self.character_key(art, model_url)?;
        let character = self.ready_for(art, model_url)?;
        let effective = self.effective_profile(&key, profile);
        move_pace_for(
            &shared.manifest,
            &shared.clips,
            &effective,
            character.hip_height_m,
            squares,
            square_m,
        )
    }

    /// When the effect of action `state` (`variant_index`) leaves a modelled figure under
    /// `profile`, in milliseconds from the action's start; `None` while not drawn as its model.
    pub fn release_ms_for(
        &self,
        art: Option<&str>,
        model_url: Option<&str>,
        profile: &AnimProfile,
        state: AnimState,
        variant_index: u64,
    ) -> Option<f64> {
        let key = self.character_key(art, model_url)?;
        self.ready_for(art, model_url)?;
        let effective = self.effective_profile(&key, profile);
        Some(release_ms_for(
            &self.shared.as_ref()?.manifest,
            &effective,
            state,
            variant_index,
        ))
    }

    /// How many figures are drawn as their models.
    pub fn drawn_count(&self) -> usize {
        self.drawn.len()
    }

    pub fn visible_count(&self) -> usize {
        self.drawn.values().filter(|state| state.visible).count()
    }

    /// Each figure drawn as its model, by id, with its drawn crown-to-sole height in metres
    /// (its rig's measured height times the scale it is drawn at), for the page's diagnostics.
    pub fn measured_heights_m(&self) -> Vec<(String, f32)> {
        self.drawn
            .iter()
            .filter_map(|(id, drawn)| match self.characters.get(&drawn.character) {
                Some(Slot::Ready(character)) => {
                    Some((id.clone(), character.footing.height * character.scale))
                }
                _ => None,
            })
            .collect()
    }

    /// Adds the "Figures" section to the tool panel `panel`: the anti-aliasing switch, read by
    /// `read_controls`.
    pub fn add_controls(&mut self, panel: &mut ControlPanel) {
        let Some(section) = panel.section("Figures") else {
            return;
        };
        let on = self.aa_mode == AaMode::Multisample;
        self.aa_toggle = panel.toggle(&section, "Anti-aliasing", on);
    }

    /// Takes the tool panel's anti-aliasing switch, after one of its controls changed.
    pub fn read_controls(&mut self) {
        if let Some(toggle) = &self.aa_toggle {
            self.aa_mode = if toggle.on() {
                AaMode::Multisample
            } else {
                AaMode::Off
            };
        }
    }

    pub fn set_showcase_aa(&mut self, enabled: bool) {
        self.aa_mode = if enabled {
            AaMode::Multisample
        } else {
            AaMode::Off
        };
    }

    /// The anti-aliasing drawn: the mode asked for once the browser accepted its pipelines.
    fn aa_mode(&self) -> AaMode {
        match self.aa_check {
            PipelineCheck::Valid => self.aa_mode,
            PipelineCheck::Pending | PipelineCheck::Invalid => AaMode::Off,
        }
    }

    /// Runs idle figures' breath `breath_ms` ahead of the stage's clock: while the battle is
    /// paused its clock stands still and they keep breathing (`pause::PauseClock::breath_ms`).
    pub fn set_breath(&mut self, breath_ms: f64, paused: bool) {
        self.breath_ms = breath_ms;
        self.paused = paused;
    }

    /// Figure `id`'s posed hands, chest and head on the last frame, while it is drawn as its
    /// model: where effects land on it.
    pub fn anchors(&self, id: &str) -> Option<BodyAnchors> {
        self.anchors.get(id).copied()
    }

    /// Where figure `id`'s name plate points on the last frame, while it is drawn as its model:
    /// just over its own crown.
    pub fn plate(&self, id: &str) -> Option<[f32; 3]> {
        self.plates.get(id).copied()
    }

    /// Where the effect of action `state` (`variant_index`) leaves a modelled figure standing at
    /// `base` facing `heading`; `None` while it is not drawn as its model or has no release moment.
    pub fn release_point_for(
        &mut self,
        target: (Option<&str>, Option<&str>),
        profile: &AnimProfile,
        action: (AnimState, u64, Option<df_rig::WeaponClass>),
        base: [f32; 3],
        heading: f32,
    ) -> Option<[f32; 3]> {
        let (art, model_url) = target;
        let (state, variant_index, class) = action;
        let name = self.character_key(art, model_url)?;
        let effective = self.effective_profile(&name, profile);
        let shared = self.shared.as_ref()?;
        let Some(Slot::Ready(character)) = self.characters.get(&name) else {
            return None;
        };
        let performance =
            crate::performance::Performance::for_action(class, state, variant_index, None, None);
        let (motion_key, turned) = if let Some(performance) = &performance {
            (format!("db:{}", performance.id()), heading)
        } else {
            let key = shared
                .manifest
                .resolve_for(&effective, state, variant_index)?
                .motion
                .log_name();
            (
                key,
                heading + aim_turn_for(&shared.manifest, &effective, state, variant_index),
            )
        };
        let own = *self
            .releases
            .entry((name, motion_key))
            .or_insert_with(|| {
                let pose = if let Some(mut pose) =
                    performance.as_ref().and_then(|action| action.release())
                {
                    self.ik_backend.solver().enforce_limits(&mut pose);
                    pose
                } else {
                    release_pose_for(
                        &shared.manifest,
                        &shared.clips,
                        character.profile.bind_pose(),
                        &effective,
                        state,
                        variant_index,
                        self.ik_backend.solver(),
                    )?
                };
                let rig = &character.model.rig;
                let mut locals = Vec::new();
                let mut worlds = Vec::new();
                character.profile.pose_locals(rig, &pose, &mut locals);
                rig.world_matrices(&locals, &mut worlds);
                body_anchors(&character.profile, &worlds, &Mat4::IDENTITY)
            })
            .as_ref()?;
        let placed = figure_matrix(base, turned, character.scale, &character.footing, 0.0);
        let point = own.release(release_hand(state));
        Some(
            placed
                .transform_point(df_rig::Vec3::from_array(point))
                .to_array(),
        )
    }

    /// Figure `id` acts `state` (`variant_index`) at `at_ms` under `profile`, when drawn as a 3D
    /// model.
    pub fn act_for(
        &mut self,
        id: &str,
        target: (Option<&str>, Option<&str>),
        profile: &AnimProfile,
        action: (AnimState, u64),
        at_ms: f64,
        ready_ms: f64,
    ) {
        let (art, model_url) = target;
        let (state, variant_index) = action;
        if !self.is_ready_for(art, model_url) {
            return;
        }
        let Some(key) = self.character_key(art, model_url) else {
            return;
        };
        let effective = self.effective_profile(&key, profile);
        let Some(shared) = &self.shared else {
            return;
        };
        let animator = self
            .animators
            .entry(id.to_owned())
            .or_insert_with(|| Animator::with_profile(&shared.manifest, effective.clone(), at_ms));
        let start = if state == AnimState::Dodge {
            crate::animator::dodge_start_ms(
                &shared.manifest,
                &effective,
                variant_index,
                ready_ms,
                at_ms,
            )
        } else {
            at_ms
        };
        animator.set_profile(&shared.manifest, effective, start);
        animator.act_variant(state, start, variant_index);
    }

    /// Poses and places this frame's modelled `figures` at `now_ms`; the others are forgotten.
    #[allow(clippy::too_many_arguments, reason = "borrows pose and scene state")]
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        figures: &[ModelInput<'_>],
        grid: &crate::wire::GridView,
        now_ms: f64,
        scene: &mut crate::battle_scene::BattleScene,
        review: (&mut crate::review::Review, u64),
    ) {
        if self.shared.is_none() || self.pipeline_check != PipelineCheck::Valid {
            return;
        }
        let mode = self.aa_mode();
        if self.aa_check != PipelineCheck::Pending && self.aa_logged != Some(mode) {
            self.aa_logged = Some(mode);
            self.log.push(mode.log_entry(now_ms));
        }
        self.weapon_anchors.clear();
        self.blade_swings.clear();
        self.contacts.clear();
        self.bowstrings.clear();
        self.slings.clear();
        for pending in std::mem::take(&mut self.pending_cues) {
            if let Some(waiting) = self.settle_cue(pending, now_ms) {
                self.pending_cues.push(waiting);
            }
        }
        let mut old_drawn = std::mem::take(&mut self.drawn);
        let mut new_weapon_requests: Vec<String> = Vec::new();
        let mut new_motion_requests: Vec<MotionFetch> = Vec::new();
        // Pre-select the oldest overdue idle figures past their own refresh interval, strictly
        // excluding active/recovering actors and classifying settled corpses at 500 ms so visible
        // corpses never starve living visible bystanders. During active contact/cast exchanges,
        // drop to 1 idle pose per frame so hero close-ups never stall on background posing.
        let live_exchange = figures.iter().any(|f| {
            f.contact.is_some() || f.incoming_blow.is_some() || f.cast_release_ms.is_some()
        });
        let max_idle_poses_per_frame: usize = if live_exchange { 1 } else { 3 };
        let mut overdue_idle: Vec<(bool, f64, String)> = old_drawn
            .iter()
            .filter_map(|(id, old)| {
                let animator = self.animators.get(id);
                if animator.is_some_and(|a| a.recently_acted(now_ms, 600.0)) {
                    return None;
                }
                let is_settled_body = animator
                    .is_some_and(|a| matches!(a.state(), AnimState::Down | AnimState::Death))
                    && !old.falls.is_active_physics();
                let live_visible = old.visible && !is_settled_body;
                let min_gap = if live_visible { 48.0 } else { 500.0 };
                let age = now_ms - old.posed_at_ms;
                (age >= min_gap).then(|| (!live_visible, old.posed_at_ms, id.clone()))
            })
            .collect();
        overdue_idle.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let idle_refresh_allow: Vec<String> = overdue_idle
            .into_iter()
            .take(max_idle_poses_per_frame)
            .map(|(_, _, id)| id)
            .collect();
        let mut idle_refreshes_this_frame: usize = 0;
        for figure in figures {
            let Some(name) = self.character_key(figure.art, figure.model_url) else {
                continue;
            };
            let effective = self.effective_profile(&name, &figure.profile);
            let Some(shared) = &self.shared else {
                continue;
            };
            let Some(Slot::Ready(character)) = self.characters.get(&name) else {
                continue;
            };
            // The same player can select a new body while keeping the same
            // inventory and height. The old palm transforms belong to its rig.
            if old_drawn
                .get(figure.id)
                .is_some_and(|old| old.character != name)
            {
                self.holds.remove(figure.id);
                self.animators.remove(figure.id);
            }
            let animator = if let Some(animator) = self.animators.get_mut(figure.id) {
                animator.set_profile(&shared.manifest, effective.clone(), now_ms);
                animator
            } else {
                self.animators
                    .entry(figure.id.to_owned())
                    .or_insert_with(|| {
                        Animator::with_profile(&shared.manifest, effective.clone(), now_ms)
                    })
            };
            let input = FigureInput {
                pose: figure.pose,
                moving: figure.moving,
                flash: figure.look.flash,
                heading: figure.heading,
            };
            let changes = animator.update_travel(
                &shared.manifest,
                &shared.clips,
                &input,
                now_ms,
                figure.travel.map(|travel| (travel, grid.square_m)),
            );
            let anim_state = animator.state();
            let waiting_draw = animator.waiting_draw(&shared.manifest, now_ms);
            let action_seq =
                waiting_draw.map_or_else(|| animator.action_sequence(), |(seq, _, _)| seq);
            let is_acting = animator.is_acting(now_ms);
            let recently_acted = animator.recently_acted(now_ms, 600.0);
            // In large crowd battles, reuse settled corpse poses (`Down`/`Death` once ragdoll
            // sleeps) at 2 Hz, off-screen idle figures at 2 Hz, and visible idle bystanders at
            // 20 Hz (48 ms) with a hard per-frame refresh cap so `pose_ms` never spikes.
            let active_fall = old_drawn
                .get(figure.id)
                .is_some_and(|old| old.falls.is_active_physics());
            let is_settled_body =
                matches!(anim_state, AnimState::Down | AnimState::Death) && !active_fall;
            let throttle_candidate = figures.len() > 6
                && !is_acting
                && !recently_acted
                && figure.moving.is_none()
                && figure.travel.is_none()
                && figure.contact.is_none()
                && figure.incoming_blow.is_none()
                && figure.cast_release_ms.is_none()
                && !figure.introducing
                && figure.duck <= 0.0
                && figure.look.flash <= 0.0
                && figure.look.fade >= 0.99
                && (matches!(anim_state, AnimState::Idle) || is_settled_body)
                && waiting_draw.is_none()
                && animator.cued_move().is_none();
            if throttle_candidate
                && let Some(old) = old_drawn.get(figure.id)
                && old.character == name
                && old.in_take == (figure.look.fade > 0.0)
            {
                let interval_ms = if is_settled_body || !old.visible {
                    500.0
                } else {
                    48.0
                };
                let within_interval =
                    now_ms >= old.posed_at_ms && now_ms - old.posed_at_ms < interval_ms;
                let prioritized = idle_refresh_allow.iter().any(|id| id == figure.id);
                let over_frame_budget = idle_refreshes_this_frame >= max_idle_poses_per_frame
                    || (!idle_refresh_allow.is_empty() && !prioritized);
                if (within_interval || over_frame_budget)
                    && let Some(kept) = old_drawn.remove(figure.id)
                {
                    self.contacts.extend_from_slice(&kept.cached_contacts);
                    scene.keep_present(figure.id, kept.visible);
                    self.drawn.insert(figure.id.to_owned(), kept);
                    continue;
                }
                idle_refreshes_this_frame += 1;
            }
            let clip_time_s = animator.action_clip_time_s(now_ms);
            let playing_clip = animator.playing_clip().cloned();
            let placements = figure.loadout.map(|loadout| {
                let state = self
                    .loadout_states
                    .entry(figure.id.to_owned())
                    .or_insert_with(|| LoadoutState {
                        equipment: Default::default(),
                        stance: LoadoutStance::initial_for(&effective, loadout),
                        active_attack_id: None,
                        step_target: None,
                        punch: None,
                        missed: false,
                    });
                let release_s = playing_clip.as_ref().and_then(|clip| clip.release_s);
                let thrown_released = anim_state == AnimState::Thrown
                    && release_s.is_some_and(|release| clip_time_s.is_some_and(|t| t >= release));
                resolve_loadout_placements(
                    loadout,
                    &LoadoutContext {
                        stance: state.stance,
                        anim_state,
                        active_attack_id: state.active_attack_id.as_deref(),
                        thrown_released,
                        profile: &effective,
                    },
                )
            });

            let mut placements = placements;
            if figure.peaceful
                && anim_state == AnimState::Idle
                && let Some(items) = &mut placements
            {
                items.retain(|p| p.slot != WeaponSlotKind::Action);
                crate::weapons::at_rest(items);
            }
            let class = placements
                .as_ref()
                .and_then(|items| items.iter().find(|item| item.is_primary_active))
                .and_then(|item| {
                    let spec = crate::weapons::srd_weapon_spec(&item.weapon_id)?;
                    Some(crate::weapons::grip_class(
                        spec.class,
                        item.mode == WeaponUseMode::TwoHanded,
                    ))
                });
            // A figure standing ready gets its motion machine once its stance and gaits are
            // in, and a new one as soon as the weapon shown in its hand changes class, so the
            // stance is always the shown weapon's: the cues waiting on it stay, and only a
            // move that plays is first let end.
            if let Some(library) = &self.motions
                && anim_state == AnimState::Idle
                && figure.pose == Pose::Standing
                && animator.engine_weapon() != Some(class)
                && !animator.engine_mid_move()
            {
                match library.machine(character.hip_height_m, class) {
                    Ok(machine) => {
                        let at_rest = self.paused
                            && animator.engine_weapon().is_none()
                            && figure.moving.is_none()
                            && !is_acting;
                        animator.attach_engine(machine, class, grid.square_m);
                        if at_rest {
                            animator.settle_loaded_guard();
                        }
                        self.log.push(attach_entry(figure.id, class, now_ms));
                    }
                    Err(MotionMiss::NotLoaded(_)) => {
                        new_motion_requests.extend(library.missing_for_figure(class));
                    }
                    Err(MotionMiss::Unplayable(_)) => {}
                }
            }
            for log in animator.take_motion_log() {
                self.log.push(motion_entry(figure.id, &log));
            }
            let performance = animator.perform(class);
            for change in changes {
                let mut log = change_entry(figure.id, &change);
                if let Some(id) = performance.filter(|_| change.to == anim_state) {
                    log.part.push_str("/db:");
                    log.part.push_str(id);
                }
                self.log.push(log);
            }
            let phase_ms = idle_phase_ms(figure.id);
            let mut pose = animator.pose_breathing(
                &shared.clips,
                character.profile.bind_pose(),
                now_ms,
                self.breath_ms + phase_ms,
            );
            let rolling = animator.rolling() && figure.pose == Pose::Standing;
            if figure.pose == Pose::Standing && !rolling {
                // The engine's reaction can outlast the shorter table act.
                // Keep the same spatial bound through recovery and handover.
                if figure.moving.is_none() && !animator.off_feet() {
                    crate::animator::on_square(&mut pose);
                }
                let watching =
                    figure.watch_target.is_some() && animator.watching() && !figure.peaceful;
                let look_at = if figure.peaceful {
                    figure.companion
                } else if watching {
                    figure.watch_target
                } else {
                    figure.aim_target
                };
                let origin = if watching { 0.90 } else { 0.73 };
                let offset = look_at.map(|at| {
                    [
                        at[0] - figure.base[0],
                        at[1]
                            - figure.base[1]
                            - character.footing.height * character.scale * origin,
                        at[2] - figure.base[2],
                    ]
                });
                if figure.duck > 0. && anim_state == AnimState::Idle && figure.moving.is_none() {
                    crate::animator::duck(&mut pose, figure.duck);
                }
                let strapped = placements.as_ref().is_some_and(|items| {
                    items.iter().any(|item| {
                        item.mode == WeaponUseMode::Shield
                            && item.socket == WeaponSocket::LeftForearm
                    })
                });
                animator.shield_guard(&mut pose, strapped, now_ms);
                animator.track(
                    &mut pose,
                    character.profile.bind_pose(),
                    offset,
                    figure.peaceful,
                    now_ms,
                );
                if !strapped
                    && matches!(
                        class,
                        Some(
                            df_rig::WeaponClass::OneHandedBlade
                                | df_rig::WeaponClass::OneHandedHafted
                        )
                    )
                    && matches!(
                        anim_state,
                        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                    )
                    && !placements.as_ref().is_some_and(|items| {
                        items.iter().any(|p| p.socket == WeaponSocket::LeftHand)
                    })
                    && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                {
                    crate::animator::balance_strike(&mut pose, ((now_ms - at) * 0.001) as f32);
                }
                if matches!(
                    class,
                    Some(
                        df_rig::WeaponClass::Thrown
                            | df_rig::WeaponClass::OneHandedBlade
                            | df_rig::WeaponClass::OneHandedHafted
                    )
                ) && matches!(
                    anim_state,
                    AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                ) && figure.attack_hit != Some(false)
                    && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                    && let Some(key) = animator.cued_move()
                {
                    crate::animator::carry_cut(&mut pose, key, ((now_ms - at) * 0.001) as f32);
                }
            }
            if let Some(travel) = figure.travel
                && matches!(anim_state, AnimState::Walk | AnimState::Run)
                && !animator.off_feet()
                && animator.cued_move().is_none()
            {
                crate::animator::balance_stride(
                    &mut pose,
                    travel.speed_m_s,
                    character.footing.height * character.scale,
                );
            }
            if figure.pose == Pose::Standing && !animator.off_feet() {
                let active = !figure.peaceful && animator.arms_by_hold();
                let staff = active
                    && class == Some(df_rig::WeaponClass::Staff)
                    && placements.as_ref().is_some_and(|items| {
                        items
                            .iter()
                            .any(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
                    });
                let paired = active
                    && class == Some(df_rig::WeaponClass::OneHandedBlade)
                    && placements
                        .as_ref()
                        .is_some_and(|items| items.iter().any(|p| p.mode == WeaponUseMode::Shield));
                let release = figure
                    .cast_release_ms
                    .map(|at| ((now_ms - at) * 0.001) as f32)
                    .or_else(|| {
                        figure
                            .contact
                            .filter(|(seq, _)| *seq == action_seq)
                            .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
                    })
                    .or_else(|| {
                        clip_time_s
                            .zip(playing_clip.as_ref())
                            .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
                    });
                animator.carry_arms(&mut pose, staff, paired, release, now_ms);
                animator.idle_balance(
                    &mut pose,
                    phase_ms,
                    now_ms,
                    active && !is_acting && figure.moving.is_none() && figure.duck == 0.,
                );
            }
            // The load shift follows the actual support phase. Apply it before
            // retargeting so foot placement, held props and cloth see one pose.
            if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name) {
                let free = figure.pose == Pose::Standing
                    && !figure.introducing
                    && figure.duck <= 0.
                    && !is_acting
                    && waiting_draw.is_none()
                    && animator.cued_move().is_none()
                    && !animator.off_feet()
                    && matches!(
                        anim_state,
                        AnimState::Idle | AnimState::Walk | AnimState::Run
                    );
                let gait = figure.travel.and_then(|_| animator.gait_phases());
                if free
                    && anim_state == AnimState::Idle
                    && figure.moving.is_none()
                    && figure.travel.is_none()
                    && let Some(library) = &self.motions
                {
                    previous.injury.prepare_idle(
                        figure.vitals,
                        phase_ms,
                        now_ms + self.breath_ms,
                        library,
                        &mut new_motion_requests,
                    );
                }
                previous.injury.apply(
                    &mut pose,
                    figure.vitals,
                    free,
                    gait,
                    phase_ms,
                    (now_ms, self.breath_ms),
                );
            }
            let mut transfers = [None; 2];
            if let Some(items) = &mut placements
                && let Some(state) = self.loadout_states.get_mut(figure.id)
            {
                let free = figure.pose == Pose::Standing
                    && !rolling
                    && !animator.off_feet()
                    && !is_acting
                    && !figure.introducing
                    && matches!(
                        anim_state,
                        AnimState::Idle | AnimState::Walk | AnimState::Run
                    );
                transfers = state.equipment.update(items, now_ms, free, &mut pose);
            }
            let rig = &character.model.rig;
            character.profile.pose_locals(rig, &pose, &mut self.locals);
            rig.world_matrices(&self.locals, &mut self.worlds);
            if figure.pose == Pose::Standing
                && figure.moving.is_none()
                && animator.lie_share() == 0.0
                && !animator.off_feet()
            {
                plant_standing_feet(
                    self.ik_backend.solver(),
                    rig,
                    &character.profile,
                    &mut self.locals,
                    &mut self.worlds,
                    &character.footing,
                );
            }
            // A figure keeps its feet, or once fallen by a clip its back, on its base whatever
            // its clip's rig was; the procedural lying places itself.
            let mut base = figure.base;
            let striking = matches!(
                anim_state,
                AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
            );
            // Release metadata describes the source take. The table can hold
            // contact while waiting for the defender or a physical die.
            let delta = figure
                .contact
                .filter(|(seq, _)| *seq == action_seq)
                .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
                .or_else(|| {
                    clip_time_s
                        .zip(playing_clip.as_ref())
                        .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
                })
                .unwrap_or(-1.);

            let missed = figure
                .contact
                .filter(|(seq, _)| *seq == action_seq)
                .and(figure.attack_hit)
                .map_or_else(
                    || self.loadout_states.get(figure.id).is_some_and(|s| s.missed),
                    |hit| !hit,
                );
            let height_m = character.footing.height * character.scale;
            let mut step_target = figure.aim_target;
            let mut step_class = class;
            let mut punch = None;
            if let Some(state) = self.loadout_states.get_mut(figure.id) {
                if striking {
                    if !state
                        .step_target
                        .is_some_and(|(seq, _, _)| seq == action_seq)
                    {
                        state.punch = None;
                    }
                    if class.is_none()
                        && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                        && let Some(motion) =
                            animator.cued_move().or(state.active_attack_id.as_deref())
                        && let Some(take) = crate::animator::Punch::new(
                            motion,
                            at,
                            figure.target_height.unwrap_or(height_m),
                        )
                    {
                        state.punch = Some(take);
                    }
                    if let Some((_, at, grip)) =
                        state.step_target.filter(|(seq, _, _)| *seq == action_seq)
                    {
                        step_class = grip;
                        step_target = Some(at);
                    } else if let Some(at) = step_target {
                        state.step_target = Some((action_seq, at, class));
                    }
                }
                if let Some(take) = state.punch
                    && (striking || anim_state == AnimState::Idle && now_ms >= take.at_ms)
                    && (now_ms - take.at_ms) < 585.
                    && figure.pose == Pose::Standing
                    && !animator.off_feet()
                {
                    punch = Some(take);
                    step_target = state.step_target.map(|(_, point, _)| point);
                }
            }
            let delta = punch.map_or(delta, |take| ((now_ms - take.at_ms) * 0.001) as f32);
            let thrust = if striking || punch.is_some() {
                crate::animator::contact_share(delta)
            } else {
                0.
            };
            use crate::animator::sole_contact::Advance;
            let heading = animator.heading().unwrap_or(figure.heading);
            let recovery = if anim_state == AnimState::Idle
                && figure.attack_hit.is_some()
                && figure.pose == Pose::Standing
                && !animator.off_feet()
                && let Some((seq, at)) = figure.contact
                && let Some((_, target, grip)) = self
                    .loadout_states
                    .get(figure.id)
                    .and_then(|s| s.step_target)
                    .filter(|(id, _, _)| *id == seq)
                && (0.0..f64::from(Advance::return_s(grip)) * 1000.).contains(&(now_ms - at))
            {
                step_class = grip;
                step_target = Some(target);
                Some(((now_ms - at) * 0.001) as f32)
            } else {
                None
            };
            let step_clock = recovery.unwrap_or(delta);
            let advance = if (striking || punch.is_some() || recovery.is_some())
                && figure.travel.is_none()
                && (-0.63..Advance::RETURN_S).contains(&step_clock)
                && let Some(at) = step_target
            {
                let gap = Vec3::new(at[0] - base[0], 0., at[2] - base[2]);
                let distance = if let Some(take) = punch {
                    take.distance(gap, height_m)
                } else {
                    Advance::distance(gap, height_m, step_class)
                };
                Some(Advance::attack(step_clock, distance, height_m, step_class))
            } else if figure.travel.is_none() && figure.pose == Pose::Standing && !figure.peaceful {
                animator.stagger_step(now_ms, height_m, heading)
            } else {
                None
            };
            if let Some(step) = &advance {
                base[0] += step.root.x;
                base[2] += step.root.z;
            }
            if rolling {
                let offset = animator.roll_offset(now_ms, height_m, grid.square_m);
                base[0] += heading.sin() * offset;
                base[2] += heading.cos() * offset;
            }
            base = ground_base(figure.pose, figure.base, base);
            let ground = Vec3::from_array(base);
            if let Some(step) = &advance {
                base[1] += step.root.y;
            }
            let can_step =
                figure.pose == Pose::Standing && animator.lie_share() == 0. && !animator.off_feet();
            // During flight the ground is the path, not the lower airborne
            // sole. The stride solver owns the vertical correction.
            if animator.lie_share() == 0.0 && !(can_step && figure.travel.is_some()) {
                // On inversion the boots are the highest part of the
                // silhouette. Let the shoulder and back support the pose.
                let fallen = rolling || figure.pose != Pose::Standing;
                let lift =
                    ground_lift(&character.profile, &self.worlds, &character.footing, fallen);
                base[1] += lift * character.scale;
            }
            let mut placed = figure_matrix(
                base,
                heading,
                character.scale,
                &character.footing,
                animator.lie_share(),
            );
            let floor = crate::battle_fall::Floor {
                grid,
                fallback: figure.base[1],
            };
            let mut stride = crate::battle_stride::Stride::default();
            let mut planted = None;
            let mut attack_feet = crate::animator::sole_contact::AttackFeet::default();
            let mut foot_handoff = old_drawn
                .get(figure.id)
                .filter(|p| p.character == name)
                .map_or_else(FootHandoff::default, |p| p.foot_handoff);
            let advancing = advance.is_some();
            let mut planned_arc = None;
            if can_step && let Some(travel) = figure.travel {
                if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name)
                {
                    stride = std::mem::take(&mut previous.stride);
                }
                let mut frame = df_anim::FootPlacementFrame {
                    rig,
                    profile: &character.profile,
                    pose: &pose,
                    figure_placed: placed,
                    terrain: &floor,
                    phases: df_anim::FootPhases::STANDING,
                    dt_s: 1. / 30.,
                    stride_scale: 1.,
                    off_feet: false,
                };
                frame.phases = animator
                    .gait_phases()
                    .unwrap_or_else(|| stride.phases(frame, &self.worlds, height_m));
                let (solved, landing) = stride.solve(
                    frame,
                    now_ms,
                    travel,
                    &mut self.locals,
                    &mut self.worlds,
                    self.ik_backend.solver(),
                    &character.footing,
                    height_m,
                    ground,
                );
                base[1] += solved.0[13] - placed.0[13];
                placed = solved;
                planted = landing;
            } else if can_step {
                let mut legs = IkPose {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed,
                };
                if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name)
                {
                    attack_feet = std::mem::take(&mut previous.attack_feet);
                }
                let arc = if attack_feet.engaged(
                    now_ms,
                    Vec3::from_array(figure.base),
                    height_m,
                    anim_state,
                    advance.is_some() || waiting_draw.is_some(),
                    animator.cued_move().is_some(),
                ) {
                    let lift = attack_feet.plant(
                        self.ik_backend.solver(),
                        &mut legs,
                        &character.footing,
                        height_m,
                        &advance.unwrap_or_default(),
                        &|x, z| floor.height(x, z),
                    );
                    if advancing {
                        planned_arc = Some(lift);
                    }
                    lift
                } else {
                    [0.; 2]
                };
                crate::animator::sole_contact::fit(
                    self.ik_backend.solver(),
                    &mut legs,
                    &character.footing,
                    height_m,
                    ground.y,
                    |x, z| floor.height(x, z),
                    arc,
                );
                base[1] += legs.placed.0[13] - placed.0[13];
                placed = legs.placed;
            }
            if can_step {
                let used_stride = figure.travel.is_some();
                if foot_handoff.last_y.is_some() && foot_handoff.used_stride != used_stride {
                    foot_handoff.blend_from_rot = foot_handoff.last_rot;
                    foot_handoff.blend_from_y = foot_handoff.last_y;
                    foot_handoff.blend_started_ms = Some(now_ms);
                }
                if let Some(start_ms) = foot_handoff.blend_started_ms {
                    let t = ((now_ms - start_ms) / FOOT_HANDOFF_MS).clamp(0.0, 1.0) as f32;
                    if t < 1.0 {
                        let s = t * t * (3.0 - 2.0 * t);
                        let mut tweaked = false;
                        for (k, bone) in LEG_BONES.iter().enumerate() {
                            if let (Some(from_q), Some(node)) = (
                                foot_handoff.blend_from_rot[k],
                                character.profile.node(*bone),
                            ) {
                                self.locals[node].rotation =
                                    from_q.slerp(self.locals[node].rotation, s);
                                tweaked = true;
                            }
                        }
                        if let Some(from_y) = foot_handoff.blend_from_y {
                            let blended_y = from_y + (placed.0[13] - from_y) * s;
                            base[1] += blended_y - placed.0[13];
                            placed.0[13] = blended_y;
                        }
                        if tweaked {
                            rig.world_matrices(&self.locals, &mut self.worlds);
                        }
                    } else {
                        foot_handoff.blend_started_ms = None;
                    }
                }
                foot_handoff.used_stride = used_stride;
                foot_handoff.last_y = Some(placed.0[13]);
                for (k, bone) in LEG_BONES.iter().enumerate() {
                    foot_handoff.last_rot[k] = character
                        .profile
                        .node(*bone)
                        .map(|node| self.locals[node].rotation);
                }
            } else {
                foot_handoff = FootHandoff::default();
            }
            let frame = crate::battle_fall::Frame {
                rig,
                profile: &character.profile,
                floor: crate::battle_fall::Floor {
                    grid,
                    fallback: figure.base[1],
                },
                condition: figure.pose,
                zero_hp: figure.vitals.0 <= 0,
                base: ground,
                now_ms,
                urgent: is_acting || figure.moving.is_some(),
                motions: self.motions.as_ref(),
            };
            let contact_start = self.contacts.len();
            let physical = old_drawn
                .get_mut(figure.id)
                .filter(|state| state.character == name)
                .and_then(|state| state.falls.update(&frame, &pose, placed));
            if let Some(physical) = &physical {
                character
                    .profile
                    .pose_locals(rig, &physical.pose, &mut self.locals);
                rig.world_matrices(&self.locals, &mut self.worlds);
                base = ground.to_array();
                placed = physical.placed;
                frame.ground_body(&mut placed, &self.worlds, height_m, &mut self.contacts);
                if let Some(state) = old_drawn.get_mut(figure.id)
                    && let Some(pt) = state.falls.check_body_impact(
                        &character.profile,
                        &self.worlds,
                        placed,
                        &frame.floor,
                        height_m,
                    )
                {
                    let cause = if figure.pose == Pose::Dead {
                        "died"
                    } else {
                        "down"
                    };
                    self.body_impacts.push((cause, pt));
                }
                if figure.pose == Pose::Dead
                    && let Some(state) = old_drawn.get_mut(figure.id)
                    && let Some([left, right]) = state.falls.fit_fallen_boots(
                        &frame.floor,
                        self.ik_backend.solver(),
                        &mut df_rig::IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        &character.footing,
                        height_m,
                        &mut self.contacts,
                    )
                    && review.0.enabled
                {
                    review.0.note(
                        review.1,
                        "fall_pose",
                        format!(
                            "actor:{}/stage:{now_ms:.1}/height:{height_m:.3}/\
                         left:{left:.4}/right:{right:.4}",
                            figure.id
                        ),
                    );
                }
            }
            if rolling && physical.is_none() {
                frame.ground_body(&mut placed, &self.worlds, height_m, &mut self.contacts);
            }
            let figure_rot = placed.rotation_quat();
            // A figure its machine poses holds its weapons by the rig library's hold
            // (`weapon_hold`). Both drivers use the action clock for the draw.
            // The engine keeps its measured grip and handles strike contact after fitting.
            // TODO(DEV-12): a browser test that a machine-driven figure's weapons are drawn at
            // their holds' frames with the fingers closed and a held bow's string in the
            // string hand, and that a figure the manifest's clips pose is drawn as before.
            let by_hold =
                animator.arms_by_hold() && physical.is_none() && figure.pose == Pose::Standing;

            if !rolling
                && physical.is_none()
                && figure.pose == Pose::Standing
                && figure.look.fade > 0.
            {
                for (ankle, toes) in [
                    (StandardBone::LeftFoot, StandardBone::LeftToes),
                    (StandardBone::RightFoot, StandardBone::RightToes),
                ] {
                    let joint = |bone| {
                        self.worlds
                            .get(character.profile.node(bone)?)
                            .map(|world| placed.transform_point(world.translation()))
                    };
                    if let Some(foot) = joint(ankle) {
                        let sole = (foot + joint(toes).unwrap_or(foot)) * 0.5;
                        let support_y = floor
                            .height(sole.x, sole.z)
                            .clamp(ground.y - 0.11, ground.y + 0.09);
                        let lift = ((sole.y - support_y) / height_m.max(0.1) - 0.06).max(0.);
                        let radius = height_m * (0.18 - lift).max(0.);
                        if radius > 0.025 {
                            self.contacts.push([sole.x, support_y, sole.z, radius]);
                        }
                    }
                }
            }
            let bow_blend_and_draw = waiting_draw.map_or_else(
                || bow_timing(anim_state, is_acting, clip_time_s, &playing_clip),
                |(_, blend, drawing)| (blend, drawing),
            );
            let bow_ready = class == Some(df_rig::WeaponClass::Bow)
                && matches!(anim_state, AnimState::Idle | AnimState::Ranged);
            let point_ready = class == Some(df_rig::WeaponClass::Thrown)
                && matches!(
                    anim_state,
                    AnimState::Idle
                        | AnimState::Melee
                        | AnimState::MeleeHeavy
                        | AnimState::Critical
                );
            let aim = step_target.map(|point| {
                let mut at = Vec3::from_array(point);
                if thrust > 0. && class == Some(df_rig::WeaponClass::Polearm) {
                    // An oversized defender's chest can sit above the
                    // attacker's head. Meet the torso on its lower ribs.
                    let excess = (figure.target_height.unwrap_or(height_m) - height_m).max(0.);
                    at.y -= (excess * 0.27).min(height_m * 0.32) * thrust;
                    if !missed && excess > 0.4 * height_m {
                        // Keep the planted step on its original line, but
                        // meet the near ribs instead of burying the blade
                        // in the centre of the larger rig.
                        let chest = figure.aim_target.map(Vec3::from_array).unwrap_or(at);
                        let toward = Vec3::new(chest.x - base[0], 0., chest.z - base[2]);
                        if let Some(dir) = toward.normalized() {
                            let near = (height_m + excess) * 0.09;
                            let point =
                                Vec3::new(chest.x, at.y.min(base[1] + height_m * 1.005), chest.z)
                                    - dir * near;
                            at = at.lerp(point, thrust);
                        }
                    }
                }
                if thrust > 0. && class == Some(df_rig::WeaponClass::Dagger) {
                    // The anchor is the centre of the defender. Stop at the
                    // near face of the torso so the short grip stays visible.
                    let ray = Vec3::new(at.x - base[0], 0., at.z - base[2]);
                    if let Some(dir) = ray.normalized() {
                        at =
                            at - dir * (figure.target_height.unwrap_or(height_m) * 0.077).min(0.21);
                    }
                }
                if missed && thrust > 0. {
                    // Direct a failed performance past the silhouette, not through it.
                    let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
                    at = at - across * (0.51 * thrust) + Vec3::UP * (0.36 * thrust);
                }
                at
            });
            if bow_ready
                && by_hold
                && bow_blend_and_draw.0 > 0.
                && physical.is_none()
                && figure.pose == Pose::Standing
                && let Some(target) = aim
            {
                let mut posed = PosedRig {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed: &placed,
                };
                posed.present_draw(ArmSide::Left, target, bow_blend_and_draw.0);
            }
            // The short authored loose starts only 233 ms before release.
            // Raise the arms on the full action clock before fitting the
            // measured hand to the grip, including on engine-driven rigs.
            if (!by_hold
                || punch.is_some()
                || (bow_ready && bow_blend_and_draw.0 > 0.)
                || (thrust > 0. && matches!(class, Some(df_rig::WeaponClass::OneHandedHafted))))
                && physical.is_none()
                && figure.pose == Pose::Standing
                && let Some(at) = aim
                && let Some(anchors) = body_anchors(&character.profile, &self.worlds, &placed)
                && (point_ready || bow_ready || thrust > 0.)
            {
                // Correct the imported performance on this actor's own proportions and
                // the live target height, before skinning, attachments and cloth.
                let sockets = character
                    .profile
                    .socket_frames(&self.worlds, &placed, figure_rot);
                let mut solve = |socket: WeaponSocket, side, goal, weight| {
                    if let Some(hand) = sockets[socket.index()] {
                        self.ik_backend.solver().solve_arm(
                            &mut IkPose {
                                rig,
                                profile: &character.profile,
                                locals: &mut self.locals,
                                worlds: &mut self.worlds,
                                placed,
                            },
                            hand.origin.lerp(goal, weight),
                            TwoBoneIkConfig {
                                side,
                                deadzone_m: 0.,
                                full_blend_m: 0.,
                                // Leave a visible elbow bend at maximum reach,
                                // including on short arms and during release.
                                max_reach_share: if bow_ready { 0.966 } else { 0.975 },
                            },
                        );
                    }
                };
                let chest = Vec3::from_array(anchors.chest);
                let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
                // Keep both hands in a relaxed low guard between actions. The source
                // clips have wildly different arm rolls and high guards on some rigs.
                let forward = Vec3::new(figure.heading.sin(), 0., figure.heading.cos());
                let low = chest + (forward * 0.13 - Vec3::UP * 0.19) * height_m;
                let right = low - across * (height_m * 0.13);
                let left = low + across * (height_m * 0.13);
                if let Some(take) = punch {
                    let socket = if take.side == ArmSide::Left {
                        WeaponSocket::LeftHand
                    } else {
                        WeaponSocket::RightHand
                    };
                    solve(socket, take.side, take.goal(chest, at, height_m), thrust);
                } else if striking && !point_ready {
                    // Blend a short reach over the Lua take at contact. Retain the
                    // authored wind-up and recovery, and let the grip solver own
                    // the support hand on two-handed moves.
                    let axis = (at - chest).normalized().unwrap_or(forward);
                    let reach = if class == Some(df_rig::WeaponClass::TwoHandedBlade) {
                        0.18
                    } else {
                        0.28
                    };
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        chest + (axis * reach - across * 0.055) * height_m,
                        thrust * 0.86,
                    );
                } else if point_ready {
                    let axis = (at - chest).normalized().unwrap_or(forward);
                    let hand = chest + (axis * 0.235 - across * 0.115) * height_m;
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        right.lerp(hand, thrust),
                        0.9 + 0.1 * thrust,
                    );
                    solve(
                        WeaponSocket::LeftHand,
                        ArmSide::Left,
                        left,
                        0.8 * (1. - thrust),
                    );
                } else {
                    // Maintain separation from the stowed blade and the torso
                    // even before or just after the actual shot.
                    let left =
                        left + (across * 0.065 + forward * 0.04 - Vec3::UP * 0.022) * height_m;
                    let weight = bow_blend_and_draw.0;
                    let draw = Vec3::from_array(anchors.head)
                        + (forward * 0.005 - across * 0.074 - Vec3::UP * 0.014) * height_m;
                    let axis = (at - draw).normalized().unwrap_or(Vec3::UP);
                    let bow = draw + axis * (height_m * 0.398);
                    let release = clip_time_s
                        .filter(|_| waiting_draw.is_none())
                        .zip(playing_clip.as_ref())
                        .and_then(|(t, clip)| Some((t - clip.release_s?) / clip.speed))
                        .unwrap_or(-1.);
                    // Let the string hand come back alongside the cheek on
                    // release instead of freezing under the chin.
                    let follow = ease_in((release + 0.012) / 0.085);
                    let pull = bow.lerp(draw, 0.46 + 0.54 * weight)
                        - (forward * 0.087 + across * 0.065 - Vec3::UP * 0.027)
                            * (height_m * follow);
                    solve(
                        WeaponSocket::LeftHand,
                        ArmSide::Left,
                        if by_hold { bow } else { left.lerp(bow, weight) },
                        if by_hold {
                            weight
                        } else {
                            0.91 + 0.09 * weight
                        },
                    );
                    solve(
                        WeaponSocket::RightHand,
                        ArmSide::Right,
                        if by_hold {
                            pull
                        } else {
                            right.lerp(pull, weight)
                        },
                        if by_hold {
                            weight
                        } else {
                            0.91 + 0.09 * weight
                        },
                    );
                }
            }
            // The wielder's head, torso and pelvis, which no weapon passes through (an arm's IK
            // leaves them where they are).
            let before_ik = character
                .profile
                .socket_frames(&self.worlds, &placed, figure_rot);
            let body = body_anchors(&character.profile, &self.worlds, &placed);
            let forward = Vec3::new(heading.sin(), 0.0, heading.cos());
            let wielder = body
                .as_ref()
                .filter(|_| physical.is_none())
                .and_then(|body| {
                    WielderBody::new(
                        body,
                        &before_ik,
                        height_m,
                        forward,
                        stands_on_guard(anim_state).then(|| Vec3::from_array(base)),
                    )
                });
            // Zero-iteration analytic 2-bone left-arm IK onto a two-handed weapon's off-hand
            // grip (`weapons::two_hand_hold`, never behind the chest or out of reach), run
            // BEFORE `skin.joint_matrices`; when the off hand can take no grip from where the
            // clip holds the weapon, the right arm first brings it in toward the guard
            // (`weapons::weapon_hand_pull`). The weapon is then drawn as that hold.
            let mut guard = crate::weapons::GuardMotion::default();
            let mut two_handed_hold = None;
            if !by_hold
                && let (Some(placements), Some(manifest)) = (&placements, &self.weapon_manifest)
                && let Some(primary) = placements
                    .iter()
                    .find(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
                && let Some(mut resolved) = manifest.resolve(&primary.weapon_id)
                && let Some(mut right) = before_ik[WeaponSocket::RightHand.index()]
                && let Some(left) = before_ik[WeaponSocket::LeftHand.index()]
                && let Some(wielder) = &wielder
            {
                character
                    .hands
                    .fit_mesh(&mut resolved, height_m, primary.slot, primary.socket);
                let meta = &resolved.meta;
                let scale = resolved.drawn_scale(height_m);
                let mut hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
                if hold.is_none()
                    && let Some(pull) =
                        weapon_hand_pull(right, left, meta, scale, resolved.girth, wielder)
                {
                    let _ = self.ik_backend.solver().solve_arm(
                        &mut IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        pull,
                        TwoBoneIkConfig {
                            side: ArmSide::Right,
                            deadzone_m: 0.0,
                            full_blend_m: 0.0,
                            ..TwoBoneIkConfig::default()
                        },
                    );
                    if let Some(moved) = character.profile.socket_frame(
                        WeaponSocket::RightHand,
                        &self.worlds,
                        &placed,
                        figure_rot,
                    ) {
                        right = moved;
                        hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
                    }
                }
                if let (Some(mut hold), Some(secondary)) = (hold, meta.secondary_grip_m) {
                    if thrust > 0.
                        && !meta.clamp_offhand_ik
                        && let Some(to) = aim.and_then(|at| (at - hold.origin).normalized())
                    {
                        let arc = df_rig::Quat::from_to(hold.rotation.rotate(Vec3::UP), to);
                        let aimed = df_rig::SocketFrame {
                            rotation: hold.rotation.slerp(arc * hold.rotation, thrust),
                            ..hold
                        };
                        let aimed = crate::weapons::settle_in_hand(
                            aimed,
                            meta,
                            scale,
                            resolved.girth,
                            wielder,
                        );
                        if wielder.holds(offhand_grip(aimed, secondary, scale)) {
                            hold = aimed;
                        }
                    }
                    if anim_state == AnimState::Idle && !meta.clamp_offhand_ik {
                        if let Some(previous) = old_drawn.get_mut(figure.id)
                            && previous.character == name
                            && previous
                                .carried
                                .as_ref()
                                .is_some_and(|items| items.contains(primary))
                        {
                            guard = std::mem::take(&mut previous.guard);
                        }
                        hold = guard.smooth(hold, meta, scale, resolved.girth, wielder, now_ms);
                    }
                    if figure.duck > 0. && !meta.clamp_offhand_ik {
                        // Fold a long prop across the knees instead of driving
                        // its end down through the ground during the crouch.
                        let tip = crate::weapons::drawn_tip(meta, resolved.girth);
                        let vector = hold.rotation.rotate(tip) * scale;
                        let floor = ground.y + 0.06 - hold.origin.y;
                        if vector.y < floor {
                            let mut level = Vec3::new(vector.x, 0., vector.z);
                            let y = (floor / vector.length().max(0.01)).clamp(-1., 1.);
                            level = level.normalized().unwrap_or(forward) * (1. - y * y).sqrt()
                                + Vec3::UP * y;
                            let lifted = df_rig::SocketFrame {
                                rotation: df_rig::Quat::from_to(vector, level) * hold.rotation,
                                ..hold
                            };
                            let lifted = crate::weapons::clear_of_body(
                                lifted,
                                meta,
                                scale,
                                &wielder.capsules,
                            );
                            if wielder.holds(offhand_grip(lifted, secondary, scale)) {
                                hold = lifted;
                            }
                        }
                    }
                    let _ = self.ik_backend.solver().solve_arm(
                        &mut IkPose {
                            rig,
                            profile: &character.profile,
                            locals: &mut self.locals,
                            worlds: &mut self.worlds,
                            placed,
                        },
                        offhand_grip(hold, secondary, scale),
                        TwoBoneIkConfig {
                            deadzone_m: 0.0,
                            full_blend_m: 0.0,
                            ..TwoBoneIkConfig::default()
                        },
                    );
                    two_handed_hold = Some(hold);
                }
            }
            // The machine's pose and the planted feet stand; now the hold: each weapon in its
            // measured hand, pointed, the off hand on a two-handed one, a shield faced out.
            let mut held = Vec::new();
            let mut contact_pivot = None;
            let mut grip_class = None;
            if by_hold
                && let (Some(placements), Some(manifest)) = (&placements, &self.weapon_manifest)
            {
                let in_hand: Vec<_> = placements
                    .iter()
                    .filter(|placement| {
                        // During spell casting, let the authored cast clip drive one-handed
                        // arms directly so WeaponHold::aim never twists a sickle/wand elbow
                        // above the shoulder.
                        if matches!(anim_state, AnimState::Cast)
                            && placement.mode == WeaponUseMode::OneHanded
                        {
                            return false;
                        }
                        matches!(
                            placement.mode,
                            WeaponUseMode::OneHanded
                                | WeaponUseMode::TwoHanded
                                | WeaponUseMode::Bow
                                | WeaponUseMode::Shield
                        )
                    })
                    .filter_map(|placement| {
                        let mut resolved = manifest.resolve(&placement.weapon_id)?;
                        curve_nocks(&mut resolved);
                        Some((placement, resolved))
                    })
                    .collect();
                let mut wanted: Vec<_> = in_hand
                    .iter()
                    .map(|(placement, resolved)| HoldRequest {
                        slot: placement.slot,
                        weapon_id: &placement.weapon_id,
                        meta: &resolved.meta,
                        scale: resolved.drawn_scale(height_m),
                        socket: placement.socket,
                        both_hands: placement.mode == WeaponUseMode::TwoHanded,
                    })
                    .collect();
                // The weapon in both hands first: its off hand is the other arm.
                wanted.sort_by_key(|request| !request.both_hands);
                let mut posed = PosedRig {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed: &placed,
                };
                let holds = self.holds.entry(figure.id.to_owned()).or_default();
                holds.carry = animator.carry_weights();
                holds.guard = animator.guard_share();
                holds.resting = animator.resting_grip(now_ms)
                    && !advancing
                    && figure.moving.is_none()
                    && figure.crossing.is_none()
                    && figure.travel.is_none()
                    && thrust <= 0.;
                grip_class = wanted
                    .first()
                    .map(|r| crate::weapons::grip_class(r.meta.class, r.both_hands));
                held = holds.pose(&character.hands, &wanted, height_m, &mut posed, now_ms);
                if let Some(bind) = figure.crossing
                    && physical.is_none()
                    && figure.pose == Pose::Standing
                    && let Some(request) = wanted
                        .iter()
                        .find(|w| w.both_hands && w.meta.class == df_rig::WeaponClass::Polearm)
                {
                    crate::weapon_hold::HeldPose::stage_crossing(
                        &mut held, &mut posed, request, bind,
                    );
                } else if (thrust > 0.
                    || (striking
                        && !missed
                        && grip_class == Some(df_rig::WeaponClass::TwoHandedHafted)
                        && (0.0..crate::weapon_hold::HAFT_RECOVERY_S).contains(&delta)))
                    && physical.is_none()
                    && let Some(target) = aim
                    && let Some((primary, _)) =
                        in_hand.iter().find(|(item, _)| item.is_primary_active)
                    && let Some(request) = wanted.iter().find(|w| w.slot == primary.slot)
                    && matches!(
                        primary.mode,
                        WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded
                    )
                {
                    // Continue the arc through the contact beat. The animated
                    // hand stays attached through approach and recovery.
                    let point = if missed && request.both_hands {
                        let across = Vec3::new(heading.cos(), 0., -heading.sin());
                        let t = (delta / 0.17).clamp(-1., 1.);
                        target + (across * 0.52 - Vec3::UP * 0.70) * t
                    } else if !missed
                        && !request.both_hands
                        && matches!(
                            request.meta.class,
                            df_rig::WeaponClass::Thrown
                                | df_rig::WeaponClass::OneHandedBlade
                                | df_rig::WeaponClass::OneHandedHafted
                        )
                        && let Some(cut) = animator.cued_move().and_then(|key| {
                            crate::weapon_hold::single_cut(
                                key,
                                target,
                                heading,
                                [height_m, figure.target_height.unwrap_or(height_m)],
                                delta,
                            )
                        })
                    {
                        cut
                    } else if primary.weapon_id == "scimitar"
                        || class == Some(df_rig::WeaponClass::OneHandedHafted)
                    {
                        let side = Vec3::new(heading.cos(), 0., -heading.sin());
                        let sweep = (delta / 0.18).clamp(-1., 1.);
                        target + (side * 0.60 - Vec3::UP * 0.44) * sweep
                    } else {
                        target
                    };
                    if !missed
                        && request.both_hands
                        && grip_class == Some(df_rig::WeaponClass::TwoHandedHafted)
                    {
                        // Keep the reach envelope and authored hand spacing.
                        // Only the final contact pass follows the loaded edge.
                        let mut meta = request.meta.clone();
                        let mut room = None;
                        if let Some((_, resolved)) =
                            in_hand.iter().find(|(p, _)| p.slot == request.slot)
                            && let Some(WeaponSlot::Ready(mesh)) =
                                self.weapons.get(resolved.mesh_id)
                            && let Some(edge) = mesh.haft_edge
                        {
                            meta.tip_offset_m = edge;
                            room = mesh.haft_bounds.map(|bounds| (bounds, base[1]));
                        }
                        crate::weapon_hold::HeldPose::stage_hafted_hit(
                            &mut held,
                            &mut posed,
                            &HoldRequest {
                                meta: &meta,
                                ..*request
                            },
                            target,
                            figure.target_height.unwrap_or(height_m),
                            delta,
                            room,
                        );
                    } else {
                        crate::weapon_hold::HeldPose::stage_contact(
                            &mut held,
                            &mut posed,
                            request,
                            point,
                            if matches!(
                                class,
                                Some(df_rig::WeaponClass::Polearm | df_rig::WeaponClass::Dagger)
                            ) {
                                thrust
                            } else {
                                thrust * thrust
                            },
                        );
                    }
                    if request.meta.class == df_rig::WeaponClass::Dagger
                        && let Some(prop) = held.iter().find(|p| p.slot == request.slot)
                    {
                        contact_pivot = prop.contact_pivot(&posed, request, thrust);
                    }
                }
                if !striking
                    && figure.pose == Pose::Standing
                    && physical.is_none()
                    && let Some((from, age)) = figure.incoming_blow
                    && let Some((primary, _)) = in_hand.iter().find(|(p, _)| {
                        p.is_primary_active
                            && matches!(p.mode, WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded)
                    })
                    && let Some(request) = wanted.iter().find(|r| r.slot == primary.slot)
                    && let Some(prop) = held.iter_mut().find(|p| p.slot == primary.slot)
                {
                    prop.open_guard(
                        &mut posed,
                        request,
                        Vec3::from_array(from) - Vec3::from_array(base),
                        age,
                        base[1],
                    );
                }
                if bow_ready
                    && bow_blend_and_draw.0 > 0.
                    && let Some(target) = aim
                    && let Some(bow) = wanted
                        .iter()
                        .find(|w| w.meta.class == df_rig::WeaponClass::Bow)
                    && let Some(grip) = held.iter_mut().find(|p| p.slot == bow.slot)
                {
                    grip.sight_bow(
                        &mut posed,
                        bow,
                        &character.hands,
                        target,
                        bow_blend_and_draw.0,
                    );
                }
            } else {
                self.holds.remove(figure.id);
            }

            let mut elbows = df_rig::ElbowGuard::default();
            if physical.is_none() && figure.pose == Pose::Standing {
                if let Some(last) = old_drawn.get(figure.id).filter(|p| p.character == name) {
                    elbows = last.elbows;
                }
                let old_sockets =
                    character
                        .profile
                        .socket_frames(&self.worlds, &placed, figure_rot);
                if matches!(
                    grip_class,
                    Some(
                        df_rig::WeaponClass::Dagger
                            | df_rig::WeaponClass::OneHandedBlade
                            | df_rig::WeaponClass::OneHandedHafted
                            | df_rig::WeaponClass::Wand
                    )
                ) {
                    let gripping = crate::weapon_hold::HeldPose::gripping(&held);
                    for (i, (side, socket)) in [
                        (ArmSide::Right, WeaponSocket::RightHand),
                        (ArmSide::Left, WeaponSocket::LeftHand),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if gripping[i]
                            && let Some(hand) = old_sockets[socket.index()]
                        {
                            let pivot = contact_pivot
                                .filter(|(s, _)| *s == side)
                                .map_or(hand.origin, |(_, tip)| tip);
                            crate::weapon_hold::guide_short_arm(
                                &mut PosedRig {
                                    rig,
                                    profile: &character.profile,
                                    locals: &mut self.locals,
                                    worlds: &mut self.worlds,
                                    placed: &placed,
                                },
                                side,
                                pivot,
                            );
                        }
                    }
                }
                let mut ik = IkPose {
                    rig,
                    profile: &character.profile,
                    locals: &mut self.locals,
                    worlds: &mut self.worlds,
                    placed,
                };
                let haft = held.iter().find_map(|prop| {
                    Some((
                        prop.haft_pivots?,
                        prop.haft_palms(ik.profile, ik.worlds, &ik.placed)?[0],
                    ))
                });
                if let Some((side, tip)) = contact_pivot {
                    elbows.apply_at_contact(&mut ik, now_ms, side, tip);
                } else if let Some((pivots, _)) = haft {
                    elbows.apply_measured_grips(&mut ik, now_ms, pivots);
                } else {
                    elbows.apply_weapon_grips(
                        &mut ik,
                        now_ms,
                        crate::weapon_hold::HeldPose::gripping(&held),
                        grip_class,
                    );
                }
                elbows.settle_free_wrist(
                    &mut ik,
                    now_ms,
                    crate::weapon_hold::HeldPose::free_hand(&held),
                );
                // Measure after the last hinge correction. Track only
                // the moving or acting rigs so a crowd of idle guards
                // cannot drown out the actual contact frames.
                if review.0.enabled && (figure.travel.is_some() || is_acting || advancing) {
                    let seq = figure
                        .contact
                        .filter(|_| figure.attack_hit.is_some() && figure.travel.is_none())
                        .map_or(review.1, |(seq, _)| seq);
                    review.0.rig_pose(
                        seq,
                        figure.id,
                        now_ms,
                        &ik,
                        crate::review::RigContact {
                            feet: &character.footing,
                            floor: &floor,
                            arc: planned_arc,
                            support: held.iter().find_map(|p| p.off_hand),
                        },
                    );
                }
                // Keep a strap attached to the corrected forearm. A hard
                // flexion stop can also move a hand just outside the grip.
                for prop in &mut held {
                    let Some(item) = placements
                        .as_ref()
                        .and_then(|p| p.iter().find(|p| p.slot == prop.slot))
                    else {
                        continue;
                    };
                    if let Some((_, old)) = haft
                        && let Some([main, support]) =
                            prop.haft_palms(&character.profile, &self.worlds, &placed)
                    {
                        prop.frame.origin = prop.frame.origin + (main - old);
                        if review.0.enabled && is_acting {
                            let local = |point| {
                                prop.frame
                                    .rotation
                                    .inverse()
                                    .rotate(point - prop.frame.origin)
                            };
                            let (a, b) = (local(main), local(support));
                            let seq = figure.contact.map_or(review.1, |(seq, _)| seq);
                            review.0.note(
                                seq,
                                "grip_pose",
                                format!(
                                    "actor:{}/stage:{now_ms:.1}/main_mm:{:.2}/support_mm:{:.2}/\
                                 spacing_mm:{:.2}",
                                    figure.id,
                                    a.x.hypot(a.z) * 1000.,
                                    b.x.hypot(b.z) * 1000.,
                                    (b.y - a.y).abs() * 1000.
                                ),
                            );
                        }
                        continue;
                    }
                    if let Some(old) = old_sockets[item.socket.index()]
                        && let Some(new) = character.profile.socket_frame(
                            item.socket,
                            &self.worlds,
                            &placed,
                            figure_rot,
                        )
                    {
                        // The two palm pivots already define the shaft.
                        // Copying the main hand roll onto it a second time
                        // would sweep the other end out of the support hand.
                        if prop.off_hand.is_some() {
                            prop.frame.origin = prop.frame.origin + (new.origin - old.origin);
                            continue;
                        }
                        let turn = new.rotation * old.rotation.inverse();
                        prop.frame.origin =
                            new.origin + turn.rotate(prop.frame.origin - old.origin);
                        prop.frame.rotation = (turn * prop.frame.rotation).normalized();
                    }
                }
            }
            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            let mut cloth = if (physical.is_some()
                || (figure.pose == Pose::Standing && animator.lie_share() == 0.))
                && scene.dress(device, figure, &name, height_m, is_acting)
            {
                let mut rig = character.cloth_rig(&self.worlds, placed, base, heading, height_m);
                if rolling || physical.is_some() {
                    rig.follow_fall();
                    rig.floor_y = frame.floor.height(rig.hips[0], rig.hips[2]);
                }
                let fit = scene.needs_surface(
                    figure.id,
                    physical.is_some() || is_acting || figure.moving.is_some(),
                    figure.pose != Pose::Standing,
                    &mut rig,
                );
                if fit {
                    character.fit_cloth(&mut rig, &self.joints, placed);
                }
                Some((rig, fit))
            } else {
                None
            };
            if let Some(anchors) = body_anchors(&character.profile, &self.worlds, &placed) {
                let crown = character.footing.crown * character.scale;
                let plate = if rolling {
                    // Anchor above the whole silhouette while the head is
                    // down. A head-following card would cover the roll.
                    let top = character
                        .footing
                        .support
                        .iter()
                        .map(|p| placed.transform_point(p.position(&self.worlds)).y)
                        .fold(anchors.head[1] + crown, f32::max);
                    label_over_head([figure.base[0], top, figure.base[2]], 0.)
                } else {
                    label_over_head(anchors.head, crown)
                };
                if let Some(slot) = self.plates.get_mut(figure.id) {
                    *slot = plate;
                } else {
                    self.plates.insert(figure.id.to_owned(), plate);
                }
                if let Some(slot) = self.anchors.get_mut(figure.id) {
                    *slot = anchors;
                } else {
                    self.anchors.insert(figure.id.to_owned(), anchors);
                }
            }
            let (key, mut state) = match old_drawn.remove_entry(figure.id) {
                Some((key, state)) if state.character == name => (key, state),
                Some((key, _)) => (key, self.new_drawn(device, &name, self.joints.len())),
                None => (
                    figure.id.to_owned(),
                    self.new_drawn(device, &name, self.joints.len()),
                ),
            };
            if physical.is_none() {
                state.stride = stride;
                state.attack_feet = attack_feet;
                state.foot_handoff = foot_handoff;
                state.planted = planted;
            } else {
                state.stride = Default::default();
                state.attack_feet = Default::default();
                state.foot_handoff = FootHandoff::default();
                state.planted = None;
            }
            state.guard = guard;
            state.elbows = elbows;
            state.in_take = figure.look.fade > 0.;
            // The fingers close on what the hold has them hold, on the figure's own skin.
            state.hands = state
                .hands
                .next(figure.pose, frame.zero_hp, physical.is_some());
            let empty = state.hands == dropped_gear::Hands::Empty;
            let mut closing = if empty {
                [None; 2]
            } else {
                finger_closing(&held)
            };
            if punch.is_some() && !empty && physical.is_none() {
                for side in [ArmSide::Left, ArmSide::Right] {
                    if character.hands.of(side).is_some() {
                        FigureHands::draw_fingers(&mut closing, side);
                    }
                }
            }
            if by_hold
                && bow_ready
                && bow_blend_and_draw.1
                && bow_blend_and_draw.0 > 0.25
                && let Some(grip) = held.iter().find(|grip| {
                    placements.as_ref().is_some_and(|items| {
                        items
                            .iter()
                            .any(|p| p.slot == grip.slot && p.mode == WeaponUseMode::Bow)
                    })
                })
            {
                let draw_side = if grip.side == ArmSide::Left {
                    ArmSide::Right
                } else {
                    ArmSide::Left
                };
                if character.hands.of(draw_side).is_some() {
                    FigureHands::draw_fingers(&mut closing, draw_side);
                }
            }
            state.fit_fingers(device, character, closing);
            if state.previous.is_none() {
                state.falls.first_seen(figure.pose);
            }
            state.falls.remember(&self.locals, placed, ground, now_ms);
            let (before, joints_before) = match &state.previous {
                Some((before, joints_before)) => (*before, joints_before.as_slice()),
                None => (placed, self.joints.as_slice()),
            };
            let mut shaded = figure.look;
            shaded.tint = state.shading.sample(figure.pose, shaded.tint, now_ms);
            let look = &shaded;
            let factor = character.base_colour_factor;
            let tint: [f32; 3] =
                std::array::from_fn(|channel| look.tint[channel] * factor[channel]);
            let footing = &character.footing;
            let uniform_bytes = pack_figure_uniform(
                &placed,
                &before,
                tint,
                look,
                self.joints.len() as f32,
                [
                    footing.feet[0],
                    footing.feet[1],
                    footing.feet[2],
                    1.0 / footing.height.max(1e-3),
                ],
                &look.body,
                character.pbr_factors,
                character.emissive_factor,
                0.,
            );
            queue.write_buffer(&state.uniform, 0, &uniform_bytes);
            self.joint_bytes.clear();
            self.joint_bytes.extend(
                self.joints
                    .iter()
                    .chain(joints_before)
                    .flatten()
                    .flat_map(|value| value.to_le_bytes()),
            );
            queue.write_buffer(&state.joints, 0, &self.joint_bytes);
            match &mut state.previous {
                Some((prev_placed, prev_joints)) => {
                    *prev_placed = placed;
                    prev_joints.clone_from(&self.joints);
                }
                None => state.previous = Some((placed, self.joints.clone())),
            }
            state.effect_ground = ground.to_array();
            let reach_centre = body
                .as_ref()
                .filter(|_| physical.is_some())
                .map_or([base[0], base[1] + height_m * 0.5, base[2]], |anchors| {
                    anchors.chest
                });
            let mut reach_radius = height_m * REACH_HEIGHTS;

            for instance in &mut state.weapons {
                if instance
                    .release
                    .reset_if_needed(!empty, instance.active_this_frame, now_ms)
                {
                    instance.previous = None;
                    instance.carry = None;
                }
                instance.active_this_frame = false;
            }
            // A drop freezes the actual rendered loadout, including an empty
            // hand after a throw. Only a first snapshot needs a resting prop.
            if empty {
                if state.carried.is_none()
                    && let Some(loadout) = figure.loadout
                {
                    state.carried = Some(resolve_loadout_placements(
                        loadout,
                        &LoadoutContext {
                            stance: LoadoutStance::initial_for(&effective, loadout),
                            anim_state: AnimState::Idle,
                            active_attack_id: None,
                            thrown_released: false,
                            profile: &effective,
                        },
                    ));
                }
            } else if physical.is_none() {
                state.carried = placements;
            }
            if let (Some(placements), Some(manifest)) = (&state.carried, &self.weapon_manifest) {
                let sockets = character
                    .profile
                    .socket_frames(&self.worlds, &placed, figure_rot);
                let aim_dir = Vec3::new(figure.heading.sin(), 0.0, figure.heading.cos());
                // The crown as posed (a crouched stance stands lower than the figure's height).
                let room = SlingRoom {
                    crown_y: body.as_ref().map_or(base[1] + height_m, |body| {
                        posed_crown_y(
                            Vec3::from_array(body.head),
                            Vec3::from_array(body.chest),
                            character.footing.crown * character.scale,
                        )
                    }),
                    floor_y: base[1],
                    forward,
                };
                let terrain = &frame.floor;
                let covered_back =
                    physical.is_none() && cloth.is_some() && scene.covers_back(figure.id);
                for placement in placements {
                    let Some(mut resolved) = manifest.resolve(&placement.weapon_id) else {
                        continue;
                    };
                    curve_nocks(&mut resolved);
                    character.hands.fit_mesh(
                        &mut resolved,
                        height_m,
                        placement.slot,
                        placement.socket,
                    );
                    let mesh_id = resolved.mesh_id.to_owned();
                    if !self.wanted_weapons.contains(&mesh_id) {
                        new_weapon_requests.push(mesh_id.clone());
                    }
                    let total_scale = resolved.drawn_scale(height_m);
                    if state.hands.released(placement.socket) {
                        let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&mesh_id) else {
                            continue;
                        };
                        let instance = self.weapon_instance(
                            device,
                            &mut state.weapons,
                            placement.slot,
                            mesh_id,
                        );
                        let sign = if placement.socket == WeaponSocket::LeftHand {
                            1.
                        } else {
                            -1.
                        };
                        let side = Vec3::new(heading.cos(), 0., -heading.sin()) * sign;
                        let fallback = weapon_matrix(
                            df_rig::SocketFrame {
                                origin: ground,
                                rotation: df_rig::Quat::IDENTITY,
                            },
                            total_scale,
                            resolved.girth,
                            resolved.meta.class,
                        );
                        let (matrix, impact) = instance.release.drop_item(&dropped_gear::Release {
                            fallback,
                            shape: &mesh.shape,
                            material: dropped_gear::Material::for_item(
                                &placement.weapon_id,
                                resolved.meta.class,
                            ),
                            floor: &frame.floor,
                            base: ground,
                            side,
                            now_ms,
                        });
                        if let Some(hit) = impact {
                            self.gear_impacts.push(hit);
                        }
                        instance.release.contacts(&frame.floor, &mut self.contacts);
                        // Keep the original PBR material after separation. The
                        // corpse's tint, flash and condition effects stay on it.
                        let dropped_look = ModelLook {
                            tint: [1.; 3],
                            flash: 0.,
                            grey: 0.,
                            rim: [0.; 3],
                            shimmer: 0.,
                            body: [[0.; 4]; 5],
                            ..*look
                        };
                        let tint = std::array::from_fn(|i| mesh.base_colour_factor[i]);
                        let length = resolved.meta.length_m.max(0.1);
                        let bytes = pack_figure_uniform(
                            &matrix,
                            &instance.previous.unwrap_or(matrix),
                            tint,
                            &dropped_look,
                            1.,
                            [0., 0., 0., 1. / length],
                            &dropped_look.body,
                            mesh.pbr_factors,
                            mesh.emissive_factor,
                            0.,
                        );
                        queue.write_buffer(&instance.uniform, 0, &bytes);
                        instance.active_this_frame = true;
                        instance.previous = Some(matrix);
                        reach_radius = reach_radius.max(
                            (matrix.translation() - Vec3::from_array(reach_centre)).length()
                                + total_scale * length,
                        );
                        if placement.mode == WeaponUseMode::Bow
                            && let (Some(top), Some(bottom)) = (
                                resolved.meta.bowstring_top_m,
                                resolved.meta.bowstring_bottom_m,
                            )
                        {
                            let at = |p| {
                                matrix.translation()
                                    + matrix
                                        .rotation_quat()
                                        .rotate(Vec3::from_array(p) * total_scale)
                            };
                            let (top, bottom) = (at(top), at(bottom));
                            self.bowstrings.insert(
                                figure.id.to_owned(),
                                BowstringDraw {
                                    seq: 0,
                                    arrow_direction: forward.to_array(),
                                    top: top.to_array(),
                                    nock: ((top + bottom) * 0.5).to_array(),
                                    bottom: bottom.to_array(),
                                    is_drawing: false,
                                },
                            );
                        }
                        continue;
                    }
                    let Some(base_frame) = sockets[placement.socket.index()] else {
                        continue;
                    };
                    let hold = two_handed_hold.filter(|_| {
                        placement.mode == WeaponUseMode::TwoHanded && placement.is_primary_active
                    });
                    // Where a machine-driven figure's hold has this weapon.
                    let grip = held.iter().find(|pose| pose.slot == placement.slot);
                    let frame = match (placement.mode, hold) {
                        // Released arms are driven by the solver. Keep every attachment on
                        // its posed socket without bow aim or a standing two-hand constraint.
                        _ if physical.is_some() => state
                            .weapons
                            .iter()
                            .find(|item| item.slot == placement.slot && item.mesh_id == mesh_id)
                            .and_then(|item| item.carry.as_ref())
                            .map_or(base_frame, |offset| {
                                offset.follow(base_frame, &resolved.meta, total_scale, &frame.floor)
                            }),
                        _ if grip.is_some() => {
                            let frame = grip.map_or(base_frame, |grip| grip.frame);
                            if placement.mode == WeaponUseMode::Bow {
                                // Read the nock from the hand after the whole draw has turned.
                                let string_hand = if placement.socket == WeaponSocket::LeftHand {
                                    WeaponSocket::RightHand
                                } else {
                                    WeaponSocket::LeftHand
                                };
                                let string = held_bow_string(
                                    frame,
                                    &resolved.meta,
                                    total_scale,
                                    character
                                        .hands
                                        .string_point(
                                            if string_hand == WeaponSocket::RightHand {
                                                ArmSide::Right
                                            } else {
                                                ArmSide::Left
                                            },
                                            &character.profile,
                                            &self.worlds,
                                            &placed,
                                        )
                                        .or_else(|| {
                                            sockets[string_hand.index()].map(|hand| hand.origin)
                                        }),
                                    bow_blend_and_draw.1 && bow_blend_and_draw.0 >= 0.42,
                                );
                                self.bowstrings.insert(
                                    figure.id.to_owned(),
                                    BowstringDraw {
                                        seq: action_seq,
                                        arrow_direction: string.arrow.to_array(),
                                        top: string.top.to_array(),
                                        nock: string.nock.to_array(),
                                        bottom: string.bottom.to_array(),
                                        is_drawing: string.drawn,
                                    },
                                );
                            }
                            frame
                        }
                        (_, Some(hold)) => hold,
                        (WeaponUseMode::Bow, None) => {
                            let mut left =
                                sockets[WeaponSocket::LeftHand.index()].unwrap_or(base_frame);
                            let right = sockets[WeaponSocket::RightHand.index()].unwrap_or(left);
                            let (aim_blend, is_drawing) = bow_blend_and_draw;
                            // Source rig hand rolls vary. Stabilise the prop's up axis
                            // against the horizon as it rises onto the sight line.
                            if let Some(direction) =
                                aim.and_then(|at| (at - left.origin).normalized())
                                && let Some(across) = Vec3::UP.cross(direction).normalized()
                            {
                                let upright = df_rig::Quat::from_basis(
                                    across,
                                    direction.cross(across),
                                    direction,
                                );
                                left.rotation = left
                                    .rotation
                                    .slerp(upright, if bow_ready { 1. } else { aim_blend });
                            }
                            let top = Vec3::from_array(resolved.meta.bowstring_top_m.unwrap_or([
                                0.0,
                                resolved.meta.length_m * 0.48,
                                -0.15,
                            ]));
                            let bot =
                                Vec3::from_array(resolved.meta.bowstring_bottom_m.unwrap_or([
                                    0.0,
                                    -resolved.meta.length_m * 0.48,
                                    -0.15,
                                ]));
                            let rest = Vec3::from_array(resolved.meta.tip_offset_m);
                            let solved = solve_bow_aim(&BowAimInput {
                                left_hand: left,
                                right_hand: right,
                                aim_target_world: figure.aim_target.map(Vec3::from_array),
                                fallback_aim_direction: aim_dir,
                                aim_blend,
                                is_drawing,
                                bowstring_top_local: top,
                                bowstring_bottom_local: bot,
                                arrow_rest_local: rest,
                                weapon_scale: total_scale,
                            });
                            // Hand IK can leave a small lateral offset at the rest. Bring the
                            // shaft and drawn string onto one ray through the rest and
                            // the live chest, keeping the animated draw length.
                            let mut nock = solved.string_nock_world;
                            let mut shaft = solved.arrow_direction;
                            if is_drawing
                                && let Some(to) =
                                    aim.and_then(|at| (at - solved.arrow_rest_world).normalized())
                            {
                                let length = (solved.arrow_rest_world - nock).length();
                                shaft = shaft.lerp(to, aim_blend).normalized().unwrap_or(to);
                                nock = solved.arrow_rest_world - shaft * length;
                            }
                            self.bowstrings.insert(
                                figure.id.to_owned(),
                                BowstringDraw {
                                    seq: action_seq,
                                    arrow_direction: shaft.to_array(),
                                    top: solved.string_top_world.to_array(),
                                    nock: nock.to_array(),
                                    bottom: solved.string_bottom_world.to_array(),
                                    is_drawing,
                                },
                            );
                            solved.bow_frame
                        }
                        (mode, None) => {
                            let Some(frame) = held_weapon_frame(
                                mode,
                                placement.socket,
                                &sockets,
                                &resolved.meta,
                                total_scale,
                                &room,
                            ) else {
                                continue;
                            };
                            frame
                        }
                    };
                    let mut frame = frame;
                    if figure.peaceful
                        && figure.id == "hero_archer"
                        && placement.mode == WeaponUseMode::Stowed
                        && resolved.meta.class == df_rig::WeaponClass::Bow
                    {
                        let side = Vec3::new(heading.cos(), 0., -heading.sin());
                        frame.origin = frame.origin + side * (0.145 * height_m);
                    }
                    if physical.is_none()
                        && grip.is_none()
                        && placement.is_primary_active
                        && !point_ready
                        && placement.mode == WeaponUseMode::OneHanded
                        && thrust > 0.
                        && let Some(to) = aim.and_then(|at| (at - frame.origin).normalized())
                    {
                        let arc = df_rig::Quat::from_to(frame.rotation.rotate(Vec3::UP), to);
                        frame.rotation = frame.rotation.slerp(arc * frame.rotation, thrust);
                    }
                    if physical.is_none()
                        && grip.is_none()
                        && placement.is_primary_active
                        && point_ready
                        && let Some(to) = aim.and_then(|at| (at - frame.origin).normalized())
                    {
                        let ready = (aim_dir * 0.42 + Vec3::UP).normalized().unwrap_or(Vec3::UP);
                        let line = ready.lerp(to, thrust).normalized().unwrap_or(to);
                        let delta = df_rig::Quat::from_to(frame.rotation.rotate(Vec3::UP), line);
                        frame.rotation = delta * frame.rotation;
                    }
                    // A weapon never passes through its wielder's head, torso or pelvis: in
                    // hand it swings about its grip just clear of them, on the back it sits out
                    // (a two-handed hold is drawn so already).
                    let frame = match &wielder {
                        Some(wielder) if hold.is_none() && grip.is_none() => body_clear_frame(
                            frame,
                            placement.mode,
                            placement.socket,
                            &resolved.meta,
                            total_scale,
                            resolved.girth,
                            wielder,
                        ),
                        _ => frame,
                    };
                    let mut frame = frame;
                    if covered_back
                        && matches!(
                            placement.socket,
                            WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                        )
                    {
                        // The rigid back clearance covers the body. Space the sling
                        // outside the cloak as well, along the local back normal.
                        let layer = if resolved.meta.class == df_rig::WeaponClass::Bow {
                            0.043
                        } else {
                            0.037
                        };
                        frame.origin = frame.origin
                            + crate::weapons::sling_normal(frame, resolved.meta.class)
                                * (height_m * layer);
                    }
                    if physical.is_none()
                        && let Some(transfer) =
                            crate::equipment::transfer_for(&transfers, placement)
                        && let Some(mut stored) = held_weapon_frame(
                            transfer.mode,
                            transfer.socket,
                            &sockets,
                            &resolved.meta,
                            total_scale,
                            &room,
                        )
                    {
                        if covered_back
                            && matches!(
                                transfer.socket,
                                WeaponSocket::BackCenter | WeaponSocket::BackDiagonal
                            )
                        {
                            let layer = if resolved.meta.class == df_rig::WeaponClass::Bow {
                                0.043
                            } else {
                                0.037
                            };
                            stored.origin = stored.origin
                                + crate::weapons::sling_normal(stored, resolved.meta.class)
                                    * (height_m * layer);
                        }
                        frame = transfer.frame(stored, frame);
                    }
                    let pole = matches!(
                        resolved.meta.class,
                        df_rig::WeaponClass::Polearm | df_rig::WeaponClass::Thrown
                    ) && matches!(
                        placement.socket,
                        WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                    );
                    if (pole
                        || (placement.socket == WeaponSocket::BackCenter
                            && resolved.meta.class == df_rig::WeaponClass::Bow))
                        && physical.is_none()
                        && look.fade > 0.95
                        && let Some(anchors) = &body
                    {
                        let chest = Vec3::from_array(anchors.chest);
                        let axis = frame.rotation.rotate(Vec3::UP);
                        let mut shoulder = Vec3::from_array(anchors.left_shoulder);
                        // Attach the leather loops to the middle of the shaft,
                        // even when the grip is close to one end.
                        let (middle, spread) = if pole {
                            if (shoulder - chest).dot(axis) < 0.
                                && let Some(joint) =
                                    character.profile.node(StandardBone::RightUpperArm)
                                && let Some(matrix) = self.worlds.get(joint)
                            {
                                shoulder = placed.transform_point(matrix.translation());
                            }
                            (
                                resolved.meta.tip_offset_m[1] - resolved.meta.length_m * 0.5,
                                0.13,
                            )
                        } else {
                            (0., 0.063)
                        };
                        let scale = height_m / 1.75;
                        let strap = shoulder.lerp(chest, 0.33)
                            + (Vec3::UP * 0.052 - forward * 0.06) * scale;
                        let lower = chest + (chest - shoulder) * 0.78
                            - (Vec3::UP * 0.18 + forward * 0.09) * scale;
                        for (anchor, side) in [(strap, 1.), (lower, -1.)] {
                            let loop_at =
                                frame.origin + axis * ((middle + spread * side) * total_scale);
                            crate::projectiles::add_sling(
                                &mut self.slings,
                                anchor.to_array(),
                                loop_at.to_array(),
                                scale,
                            );
                        }
                    }
                    if physical.is_some()
                        && matches!(
                            placement.socket,
                            WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                        )
                        && let Some(anchors) = &body
                        && let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&mesh_id)
                    {
                        let chest = Vec3::from_array(anchors.chest);
                        let left = Vec3::from_array(anchors.left_shoulder);
                        let side = if placement.mode == WeaponUseMode::StowedCrossedBack {
                            chest + (chest - left)
                        } else {
                            left
                        };
                        frame = mesh.shape.rest_sling(
                            frame,
                            resolved.meta.class,
                            total_scale,
                            resolved.girth,
                            [chest, side, Vec3::from_array(anchors.head)],
                            terrain,
                        );
                    }
                    let girth = resolved.girth;
                    let m_now = weapon_matrix(frame, total_scale, girth, resolved.meta.class);
                    // Project the string attachments through the final rendered transform,
                    // including the clearance adjustment and nonuniform mesh scale.
                    if placement.mode == WeaponUseMode::Bow
                        && let Some(string) = self.bowstrings.get_mut(figure.id)
                        && let (Some(top), Some(bottom)) = (
                            resolved.meta.bowstring_top_m,
                            resolved.meta.bowstring_bottom_m,
                        )
                    {
                        // The local nocks already include the mesh thickness.
                        let uniform = frame.matrix(total_scale);
                        let top = uniform.transform_point(Vec3::from_array(top));
                        let bottom = uniform.transform_point(Vec3::from_array(bottom));
                        string.top = top.to_array();
                        string.bottom = bottom.to_array();
                        if !string.is_drawing {
                            string.nock = ((top + bottom) * 0.5).to_array();
                        }
                    }
                    let tip_world =
                        m_now.transform_point(Vec3::from_array(resolved.meta.tip_offset_m));
                    let tip_dist = (tip_world - Vec3::from_array(reach_centre)).length();
                    reach_radius = reach_radius.max(tip_dist + 0.15);

                    let blade_base_local = resolved.meta.blade_base_m.unwrap_or([0.0, 0.12, 0.0]);
                    let blade_base_world =
                        m_now.transform_point(Vec3::from_array(blade_base_local));
                    let is_blade = is_blade_class(resolved.meta.class);
                    let in_attack_swing = is_acting
                        && physical.is_none()
                        && matches!(
                            anim_state,
                            AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                        );
                    if in_attack_swing
                        && is_blade
                        && matches!(
                            placement.mode,
                            WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded
                        )
                    {
                        self.blade_swings.insert(
                            (figure.id.to_owned(), placement.slot),
                            BladeSwingSample {
                                slot: placement.slot,
                                blade_base_world_pos: blade_base_world.to_array(),
                                tip_world_pos: tip_world.to_array(),
                                at_ms: now_ms,
                            },
                        );
                    }

                    if placement.is_primary_active {
                        let tip_world = match self.weapons.get(&mesh_id) {
                            Some(WeaponSlot::Ready(mesh))
                                if placement.mode == WeaponUseMode::TwoHanded
                                    && crate::weapons::grip_class(resolved.meta.class, true)
                                        == df_rig::WeaponClass::TwoHandedHafted =>
                            {
                                mesh.haft_edge
                                    .map(|p| m_now.transform_point(Vec3::from_array(p)))
                                    .unwrap_or(tip_world)
                            }
                            _ => tip_world,
                        };
                        if review.0.enabled
                            && figure.attack_hit.is_some()
                            && let Some((seq, _)) = figure.contact
                        {
                            let p = frame.origin;
                            review.0.note(
                                seq,
                                "held_prop",
                                format!(
                                    "actor:{}/stage:{now_ms:.1}/item:{}/mode:{:?}/loaded:{}/\
                                 grip:{:.3}_{:.3}_{:.3}/tip:{:.3}_{:.3}_{:.3}",
                                    figure.id,
                                    placement.weapon_id,
                                    placement.mode,
                                    matches!(
                                        self.weapons.get(&mesh_id),
                                        Some(WeaponSlot::Ready(_))
                                    ),
                                    p.x,
                                    p.y,
                                    p.z,
                                    tip_world.x,
                                    tip_world.y,
                                    tip_world.z
                                ),
                            );
                        }
                        self.weapon_anchors.insert(
                            figure.id.to_owned(),
                            WeaponAnchors {
                                grip_world_pos: frame.origin.to_array(),
                                blade_base_world_pos: blade_base_world.to_array(),
                                tip_world_pos: tip_world.to_array(),
                            },
                        );
                        if in_attack_swing
                            && !is_blade
                            && let Some(anchors) = self.weapon_anchors.get(figure.id)
                        {
                            scene.swing(
                                figure.id,
                                clip_time_s.unwrap_or((now_ms * 0.001) as f32),
                                *anchors,
                            );
                        }
                    }

                    let Some(WeaponSlot::Ready(weapon_gpu)) = self.weapons.get(&mesh_id) else {
                        continue;
                    };
                    let instance =
                        self.weapon_instance(device, &mut state.weapons, placement.slot, mesh_id);
                    let m_prev = instance.previous.unwrap_or(m_now);
                    if placement.is_primary_active
                        && let Some((rig, _)) = &mut cloth
                    {
                        rig.fit_prop(&weapon_gpu.prop_profile, m_now, m_prev);
                    }
                    let w_factor = weapon_gpu.base_colour_factor;
                    let w_tint: [f32; 3] =
                        std::array::from_fn(|channel| look.tint[channel] * w_factor[channel]);
                    let blade_span = resolved.meta.length_m.max(0.1);
                    // A thin dark shaft otherwise disappears against shadowed stone
                    // at the peak of a fast swing. Maintain a warm reflected-light floor.
                    let mut emissive = weapon_gpu.emissive_factor;
                    if point_ready && placement.is_primary_active {
                        for (value, floor) in emissive.iter_mut().zip([0.17, 0.095, 0.041]) {
                            *value = value.max(floor);
                        }
                    }
                    let blade_light = if placement.is_primary_active
                        && resolved.meta.class == df_rig::WeaponClass::Dagger
                    {
                        thrust
                    } else if placement.is_primary_active
                        && placement.mode == WeaponUseMode::TwoHanded
                        && crate::weapons::grip_class(resolved.meta.class, true)
                            == df_rig::WeaponClass::TwoHandedHafted
                    {
                        // This class has a broad metal head and a wooden handle.
                        // Preserve a continuous sky reflection through the lift.
                        2.
                    } else if pole {
                        -1.
                    } else {
                        0.
                    };
                    let weapon_uniform = pack_figure_uniform(
                        &m_now,
                        &m_prev,
                        w_tint,
                        look,
                        1.0,
                        [0.0, 0.0, 0.0, 1.0 / blade_span],
                        &[[0.0; 4]; 5],
                        weapon_gpu.pbr_factors,
                        emissive,
                        blade_light,
                    );
                    if physical.is_none() {
                        instance.carry =
                            Some(crate::battle_fall::Carry::from_world(base_frame, frame));
                    }
                    queue.write_buffer(&instance.uniform, 0, &weapon_uniform);
                    instance.release.hold(m_now, now_ms);
                    instance.previous = Some(m_now);
                    instance.active_this_frame = true;
                }
            }
            if let Some((rig, fit)) = cloth {
                scene.pose(device, queue, figure.id, rig, fit);
            }
            // Dissolve the independent ambient footprint with its caster.
            // Zero radius terminates the GPU support array, so remove
            // invisible samples instead of leaving holes before later actors.
            if figure.look.fade < 0.01 {
                self.contacts.truncate(contact_start);
            } else if figure.look.fade < 1. {
                for contact in &mut self.contacts[contact_start..] {
                    contact[3] *= figure.look.fade.sqrt();
                }
            }
            state.reach = (reach_centre, reach_radius);
            state.posed_at_ms = now_ms;
            state.cached_contacts = self.contacts[contact_start..].to_vec();
            self.drawn.insert(key, state);
        }
        if !new_weapon_requests.is_empty() {
            for mesh_id in new_weapon_requests {
                self.wanted_weapons.insert(mesh_id);
            }
            self.request_weapons();
        }
        self.request_motions(new_motion_requests);
        self.animators.retain(|id, _| self.drawn.contains_key(id));
        self.holds.retain(|id, _| self.drawn.contains_key(id));
        // A cue can precede the actor's first uploaded mesh. Keep their
        // loadout through streaming gaps until reset_aim starts a new fight.
        self.anchors.retain(|id, _| self.drawn.contains_key(id));
        self.weapon_anchors
            .retain(|id, _| self.drawn.contains_key(id));
        self.bowstrings.retain(|id, _| self.drawn.contains_key(id));
        self.plates.retain(|id, _| self.drawn.contains_key(id));
    }

    /// A figure's GPU state for a character of `joints` joints.
    fn new_drawn(&self, device: &wgpu::Device, character: &str, joints: usize) -> Drawn {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield model figure"),
            size: FIGURE_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let joint_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield model joints"),
            size: (joints.max(1) * 2 * 64) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield model figure"),
            layout: &self.figure_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: joint_buffer.as_entire_binding(),
                },
            ],
        });
        Drawn {
            character: character.to_owned(),
            falls: Default::default(),
            injury: Default::default(),
            stride: Default::default(),
            attack_feet: Default::default(),
            foot_handoff: FootHandoff::default(),
            effect_ground: [0.; 3],
            elbows: Default::default(),
            planted: None,
            shading: Default::default(),
            hands: Default::default(),
            carried: None,
            guard: Default::default(),
            uniform,
            joints: joint_buffer,
            group,
            previous: None,
            reach: ([0.0; 3], 0.0),
            visible: true,
            in_take: true,
            weapons: Vec::new(),
            closed: None,
            posed_at_ms: f64::NEG_INFINITY,
            cached_contacts: Vec::new(),
        }
    }

    fn weapon_instance<'a>(
        &self,
        device: &wgpu::Device,
        instances: &'a mut Vec<WeaponInstanceGpu>,
        slot: WeaponSlotKind,
        mesh_id: String,
    ) -> &'a mut WeaponInstanceGpu {
        let index = instances
            .iter()
            .position(|i| i.slot == slot)
            .unwrap_or_else(|| {
                let index = instances.len();
                instances.push(self.new_weapon_instance(device, slot, mesh_id.clone()));
                index
            });
        let instance = &mut instances[index];
        if instance.mesh_id != mesh_id {
            instance.mesh_id = mesh_id;
            instance.previous = None;
            instance.carry = None;
            instance.release = Default::default();
        }
        instance
    }

    fn new_weapon_instance(
        &self,
        device: &wgpu::Device,
        slot: WeaponSlotKind,
        mesh_id: String,
    ) -> WeaponInstanceGpu {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield weapon uniform"),
            size: FIGURE_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield weapon figure"),
            layout: &self.figure_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.weapon_joints.as_entire_binding(),
                },
            ],
        });
        WeaponInstanceGpu {
            slot,
            mesh_id,
            uniform,
            group,
            previous: None,
            carry: None,
            release: Default::default(),
            active_this_frame: false,
        }
    }

    /// The model log entries since the last call: loads, failures and changes of state.
    pub fn take_log(&mut self) -> Vec<VfxLogEntry> {
        std::mem::take(&mut self.log)
    }

    /// Sets this frame's `camera` at `now_ms` (`previous`, the last frame's view-projection, for
    /// the velocity), before `draw`, and where this frame's figures are on its screen.
    pub fn set_camera(
        &mut self,
        queue: &wgpu::Queue,
        camera: &CameraFrame,
        previous: &ViewMatrix,
        now_ms: f64,
    ) {
        let eye = [
            camera.eye[0],
            camera.eye[1],
            camera.eye[2],
            ((now_ms / 1000.0) % 3600.0) as f32,
        ];
        let widened = if self.aa_mode().widens_highlights() {
            1.0
        } else {
            0.0
        };
        let size = [camera.width as f32, camera.height as f32, widened, 0.0];
        let view_projection = camera.view_projection();
        // Keep offscreen shadow casters and pose histories, but skip
        // rasterizing their full PBR streams in the camera pass.
        for state in self.drawn.values_mut() {
            state.visible = state.in_take
                && aa::screen_rect(
                    &view_projection,
                    [state.reach],
                    [camera.width, camera.height],
                )
                .is_some();
        }
        self.layer_rect = aa::screen_rect(
            &view_projection,
            self.drawn
                .values()
                .filter(|s| s.visible)
                .map(|state| state.reach),
            [camera.width, camera.height],
        );
        let mut camera_bytes = [0_u8; CAMERA_BYTES as usize];
        for (index, value) in view_projection
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .enumerate()
        {
            let at = index * 4;
            camera_bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.camera, 0, &camera_bytes);
    }

    /// The shared PBR environment (HDR IBL cubemap + SH irradiance + light uniform).
    pub fn pbr_environment(&self) -> &PbrEnvironment {
        &self.pbr
    }

    /// Replaces the PBR IBL cubemap and SH diffuse irradiance from a level skybox [`Cubemap`].
    pub fn set_pbr_cubemap(
        &mut self,
        queue: &wgpu::Queue,
        cubemap: &Cubemap,
        exposure: f32,
        rotation_deg: f32,
    ) {
        self.pbr.set_cubemap(queue, cubemap, exposure, rotation_deg);
    }

    /// Updates runtime PBR lighting parameters (sun angles, intensities, IBL, overrides).
    pub fn set_pbr_settings(&mut self, queue: &wgpu::Queue, settings: PbrLightSettings) {
        self.pbr.set_settings(queue, settings);
    }

    /// Bake just a few poses per frame so the first run does not block the UI.
    /// The benchmark starts its warmup only once every phase is ready.
    pub fn prepare_walk(&mut self) -> bool {
        let Some(clip) = self.shared.as_ref().and_then(|s| s.clips.get("walk")) else {
            return false;
        };
        let Some(Slot::Ready(character)) = self.characters.get("maren") else {
            return false;
        };
        let duration = clip.duration_s().max(1e-3);
        let steps = walk_steps(duration);
        if self.walk_forms.is_empty() {
            self.walk_forms.reserve_exact(steps);
        }
        for index in self.walk_forms.len()..steps.min(self.walk_forms.len() + 4) {
            let pose = clip.sample(duration * (index as f32 / steps as f32), true);
            let rig = &character.model.rig;
            character.profile.pose_locals(rig, &pose, &mut self.locals);
            rig.world_matrices(&self.locals, &mut self.worlds);
            let lift = ground_lift(&character.profile, &self.worlds, &character.footing, false);
            let base = [0., lift * character.scale, 0.];
            let placed = figure_matrix(base, 0., character.scale, &character.footing, 0.);
            let mut contact = character.cloth_rig(
                &self.worlds,
                placed,
                base,
                0.,
                character.footing.height * character.scale,
            );
            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            character.fit_cloth(&mut contact, &self.joints, placed);
            self.walk_forms.push(contact);
        }
        self.walk_forms.len() == steps
    }

    pub fn release_walk(&mut self) {
        self.walk_forms = Vec::new();
    }

    pub fn reset_crowd(&mut self) {
        self.drawn.clear();
        self.showcase_fit = None;
    }

    /// Poses a single showcase character (used by the Character Creator) with an arbitrary clip
    /// name and optional primary weapon mesh id, returning its live world-space
    /// [`crate::cloth_mesh::BodyRigFrame`] for cloth garment attachment and body collision.
    #[allow(clippy::too_many_arguments, reason = "shares character preview pass")]
    pub fn update_showcase(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        character_id: &str,
        clip_id: &str,
        clip_time_s: f32,
        base: [f32; 3],
        heading: f32,
        weapon_id: Option<&str>,
        fit_cloth: bool,
        slot: &str,
        reuse_walk: bool,
        capture_prop: Option<&mut dyn FnMut(f32, WeaponAnchors)>,
    ) -> Option<crate::cloth_mesh::BodyRigFrame> {
        if self.shared.is_none() || self.pipeline_check != PipelineCheck::Valid {
            return None;
        }
        let shared = self.shared.as_ref()?;
        let Slot::Ready(character) = self.characters.get(character_id)? else {
            return None;
        };
        let mut sample = None;
        let mut sampled_phase = None;
        let mut pose = if let Some(clip) = shared.clips.get(clip_id) {
            let duration = clip.duration_s().max(1e-3);
            let mut time = clip_time_s.rem_euclid(duration);
            if reuse_walk && character_id == "maren" && clip_id == "walk" && heading == 0.0 {
                let steps = walk_steps(duration);
                let index = ((time / duration * steps as f32).round() as usize) % steps;
                time = duration * (index as f32 / steps as f32);
                sample = Some(index);
            }
            sampled_phase = Some(time);
            clip.sample(time, true)
        } else {
            character.profile.bind_pose().clone()
        };
        let height_m = character.footing.height * character.scale;

        // Use exactly the same measured grip before skinning as in a
        // battle. Keep history on the showcase slot only for this body.
        let preview = weapon_id.filter(|id| !id.is_empty()).and_then(|id| {
            let mut item = self.weapon_manifest.as_ref()?.resolve(id)?;
            curve_nocks(&mut item);
            let (socket, mode) = item.preview_grip();
            Some((id, item, socket, mode))
        });
        let mut carry = (0., 0.);
        if let Some((_, item, _, WeaponUseMode::TwoHanded)) = &preview {
            carry =
                crate::weapon_hold::preview_carry(&mut pose, item.meta.class, clip_id, clip_time_s);
        }
        self.ik_backend.solver().enforce_limits(&mut pose);
        let rig = &character.model.rig;
        character.profile.pose_locals(rig, &pose, &mut self.locals);
        rig.world_matrices(&self.locals, &mut self.worlds);
        let lift = ground_lift(&character.profile, &self.worlds, &character.footing, false);
        let mut grounded = base;
        grounded[1] += lift * character.scale;
        let placed = figure_matrix(grounded, heading, character.scale, &character.footing, 0.0);
        let figure_rot = placed.rotation_quat();

        if self
            .drawn
            .get(slot)
            .is_none_or(|state| state.character != character_id)
            || preview.is_none()
        {
            self.holds.remove(slot);
        }
        let mut grips = Vec::new();
        if let Some((id, item, socket, mode)) = &preview {
            let request = HoldRequest {
                slot: WeaponSlotKind::MainHand,
                weapon_id: id,
                meta: &item.meta,
                scale: item.drawn_scale(height_m),
                socket: *socket,
                both_hands: *mode == WeaponUseMode::TwoHanded,
            };
            let mut posed = PosedRig {
                rig,
                profile: &character.profile,
                locals: &mut self.locals,
                worlds: &mut self.worlds,
                placed: &placed,
            };
            let holds = self.holds.entry(slot.to_owned()).or_default();
            holds.carry = carry;
            grips = holds.preview_pose(&character.hands, request, height_m, &mut posed, clock_ms());
        }

        character
            .model
            .skin
            .joint_matrices(&self.worlds, &mut self.joints);

        let (key, mut state) = match self.drawn.remove_entry(slot) {
            Some((key, state)) if state.character == character_id => (key, state),
            _ => (
                slot.to_owned(),
                self.new_drawn(device, character_id, self.joints.len()),
            ),
        };
        state.fit_fingers(device, character, finger_closing(&grips));
        let (before, joints_before) = match &state.previous {
            Some((before, joints_before)) => (*before, joints_before.as_slice()),
            None => (placed, self.joints.as_slice()),
        };
        let same_pose = state.previous.is_some()
            && before.0 == placed.0
            && joints_before == self.joints.as_slice();
        let look = ModelLook {
            tint: [1.0, 1.0, 1.0],
            rim: [0.0, 0.0, 0.0],
            flash: 0.0,
            flash_colour: [1.0, 1.0, 1.0],
            grey: 0.0,
            fade: 1.0,
            shimmer: 0.0,
            body: [[0.0; 4]; 5],
        };
        let factor = character.base_colour_factor;
        let tint = [factor[0], factor[1], factor[2]];
        let footing = &character.footing;
        let uniform_bytes = pack_figure_uniform(
            &placed,
            &before,
            tint,
            &look,
            self.joints.len() as f32,
            [
                footing.feet[0],
                footing.feet[1],
                footing.feet[2],
                1.0 / footing.height.max(1e-3),
            ],
            &look.body,
            character.pbr_factors,
            character.emissive_factor,
            0.,
        );
        queue.write_buffer(&state.uniform, 0, &uniform_bytes);
        self.joint_bytes.clear();
        self.joint_bytes.extend(
            self.joints
                .iter()
                .chain(joints_before)
                .flatten()
                .flat_map(|value| value.to_le_bytes()),
        );
        queue.write_buffer(&state.joints, 0, &self.joint_bytes);
        match &mut state.previous {
            Some((prev_placed, prev_joints)) => {
                *prev_placed = placed;
                prev_joints.clone_from(&self.joints);
            }
            None => state.previous = Some((placed, self.joints.clone())),
        }

        let mut held_prop = None;
        for instance in &mut state.weapons {
            // Never sweep across frames where the prop was absent or loading.
            if !instance.active_this_frame {
                instance.previous = None;
            }
            instance.active_this_frame = false;
        }
        let mut new_weapon_request = None;
        if let Some((_, resolved, socket, mode)) = preview {
            let mesh_id = resolved.mesh_id.to_owned();
            if !self.wanted_weapons.contains(&mesh_id) {
                new_weapon_request = Some(mesh_id.clone());
            }
            let sockets = character
                .profile
                .socket_frames(&self.worlds, &placed, figure_rot);
            let total_scale = resolved.drawn_scale(height_m);
            let room = SlingRoom {
                crown_y: grounded[1] + height_m,
                floor_y: grounded[1],
                forward: Vec3::new(heading.sin(), 0.0, heading.cos()),
            };
            // Preserve the authored aiming direction in the paired demo
            // while keeping its pivot at the fitted centre of the palm.
            let held =
                if clip_id == "archery_shot" && resolved.meta.class == df_rig::WeaponClass::Bow {
                    let phase = sampled_phase.unwrap_or_default();
                    sockets[WeaponSocket::LeftHand.index()].map(|mut left| {
                        if let Some(grip) = grips.first() {
                            left.origin = grip.frame.origin;
                        }
                        let solved = solve_bow_aim(&BowAimInput {
                            left_hand: left,
                            right_hand: sockets[WeaponSocket::RightHand.index()].unwrap_or(left),
                            aim_target_world: None,
                            fallback_aim_direction: Vec3::new(1.0, 0.0, 0.0),
                            aim_blend: (1.0 - (phase - 1.4).abs() * 1.9).clamp(0.0, 1.0),
                            is_drawing: (0.15..1.4).contains(&phase),
                            bowstring_top_local: Vec3::from_array(
                                resolved.meta.bowstring_top_m.unwrap_or([
                                    0.0,
                                    resolved.meta.length_m * 0.48,
                                    -0.15,
                                ]),
                            ),
                            bowstring_bottom_local: Vec3::from_array(
                                resolved.meta.bowstring_bottom_m.unwrap_or([
                                    0.0,
                                    -resolved.meta.length_m * 0.48,
                                    -0.15,
                                ]),
                            ),
                            arrow_rest_local: Vec3::from_array(resolved.meta.tip_offset_m),
                            weapon_scale: total_scale,
                        });
                        solved.bow_frame
                    })
                } else if let Some(grip) = grips.first() {
                    Some(grip.frame)
                } else {
                    held_weapon_frame(mode, socket, &sockets, &resolved.meta, total_scale, &room)
                };
            if let Some(frame) = held
                && let Some(WeaponSlot::Ready(weapon_gpu)) = self.weapons.get(&mesh_id)
            {
                // The primary palm may be on the narrower rear section.
                // Render exactly the diameter used for finger closure.
                let girth = grips
                    .first()
                    .and_then(|p| p.girth)
                    .map_or(resolved.girth, |g| [g; 2]);
                let m_now = weapon_matrix(frame, total_scale, girth, resolved.meta.class);
                let idx = match state
                    .weapons
                    .iter()
                    .position(|inst| inst.slot == WeaponSlotKind::MainHand)
                {
                    Some(i) => {
                        if state.weapons[i].mesh_id != mesh_id {
                            state.weapons[i].mesh_id = mesh_id;
                            state.weapons[i].previous = None;
                        }
                        i
                    }
                    None => {
                        let i = state.weapons.len();
                        state.weapons.push(self.new_weapon_instance(
                            device,
                            WeaponSlotKind::MainHand,
                            mesh_id,
                        ));
                        i
                    }
                };
                let inst = &mut state.weapons[idx];
                let m_prev = inst.previous.unwrap_or(m_now);
                held_prop = Some((&weapon_gpu.prop_profile, m_now, m_prev));
                // Supply the rendered endpoints only when the solo preview
                // requests them. An absent or loading mesh emits no sample.
                if let (Some(capture), Some(phase)) = (capture_prop, sampled_phase) {
                    let world = |point| m_now.transform_point(Vec3::from_array(point)).to_array();
                    capture(
                        phase,
                        WeaponAnchors {
                            grip_world_pos: frame.origin.to_array(),
                            blade_base_world_pos: world(
                                resolved.meta.blade_base_m.unwrap_or([0.0, 0.12, 0.0]),
                            ),
                            tip_world_pos: world(resolved.meta.tip_offset_m),
                        },
                    );
                }
                let w_factor = weapon_gpu.base_colour_factor;
                let w_tint = [w_factor[0], w_factor[1], w_factor[2]];
                let blade_span = resolved.meta.length_m.max(0.1);
                let w_uniform = pack_figure_uniform(
                    &m_now,
                    &m_prev,
                    w_tint,
                    &look,
                    1.0,
                    [0.0, 0.0, 0.0, 1.0 / blade_span],
                    &[[0.0; 4]; 5],
                    weapon_gpu.pbr_factors,
                    weapon_gpu.emissive_factor,
                    0.,
                );
                queue.write_buffer(&inst.uniform, 0, &w_uniform);
                inst.previous = Some(m_now);
                inst.active_this_frame = true;
            }
        }

        let mut cloth_rig = character.cloth_rig(&self.worlds, placed, grounded, heading, height_m);
        if !fit_cloth {
            self.showcase_fit = None;
        } else if let Some(form) = sample.and_then(|i| self.walk_forms.get(i)) {
            // Only unreleased local distances are shared. Anchors, prop motion,
            // released contacts and the simulation history belong to this actor.
            cloth_rig.reuse_surface(form);
        } else if slot == "showcase"
            && same_pose
            && let Some(saved) = &self.showcase_fit
        {
            cloth_rig = **saved;
        } else {
            character.fit_cloth(&mut cloth_rig, &self.joints, placed);
            if slot == "showcase" {
                if let Some(saved) = &mut self.showcase_fit {
                    **saved = cloth_rig;
                } else {
                    self.showcase_fit = Some(Box::new(cloth_rig));
                }
            }
        }
        if let Some((profile, now, before)) = held_prop {
            cloth_rig.fit_prop(profile, now, before);
        }
        state.reach = (
            [grounded[0], grounded[1] + height_m * 0.5, grounded[2]],
            height_m * REACH_HEIGHTS,
        );
        self.drawn.insert(key, state);
        if let Some(mesh_id) = new_weapon_request {
            self.wanted_weapons.insert(mesh_id);
            self.request_weapons();
        }
        Some(cloth_rig)
    }

    /// Draws the modelled figures into `targets`: anti-aliased through their layer, or one sample
    /// a pixel straight in.
    pub fn draw(&mut self, encoder: &mut wgpu::CommandEncoder, targets: &DrawTargets<'_>) {
        if self.drawn.is_empty() {
            if let Some(layer) = &self.layer
                && layer.scene_depth != *targets.depth
            {
                self.layer = None;
            }
            return;
        }
        // Keep hardware 4x MSAA active with hysteresis (ON <= 15, OFF > 18 visible actors) plus
        // a 30-frame (~1 s) hold so wide cuts never flicker AA while preserving 30 FPS headroom.
        let vis = self.visible_count();
        self.msaa_hold_frames = self.msaa_hold_frames.saturating_add(1);
        let want_msaa = if vis <= 15 {
            true
        } else if vis > 18 {
            false
        } else {
            self.msaa_active
        };
        if want_msaa != self.msaa_active && self.msaa_hold_frames >= 30 {
            self.msaa_active = want_msaa;
            self.msaa_hold_frames = 0;
        }
        if self.aa_mode() == AaMode::Off || !self.msaa_active {
            let mut pass = begin_scene_pass(encoder, "battlefield models", targets);
            pass.set_pipeline(&self.pipeline);
            self.draw_figures(&mut pass);
            return;
        }
        let extent = targets.depth.texture().size();
        let size = [extent.width, extent.height];
        if self.layer.as_ref().is_none_or(|layer| layer.size != size) {
            self.layer = Some(self.new_layer(size, targets.depth));
        } else if let Some(layer) = &mut self.layer
            && layer.scene_depth != *targets.depth
        {
            layer.scene_depth_group =
                scene_depth_bind_group(&self.device, &self.aa.scene_depth_layout, targets.depth);
            layer.scene_depth = targets.depth.clone();
        }
        let Some(layer) = &self.layer else {
            return;
        };
        {
            let [red, green, blue, alpha] = LAYER_CLEAR.map(f64::from);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield models layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &layer.colour,
                    depth_slice: None,
                    resolve_target: Some(&layer.resolved),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: red,
                            g: green,
                            b: blue,
                            a: alpha,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &layer.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.aa.layer);
            pass.set_bind_group(3, &layer.scene_depth_group, &[]);
            self.draw_figures(&mut pass);
        }
        let mut pass = begin_scene_pass(encoder, "battlefield models motion", targets);
        pass.set_pipeline(&self.aa.motion);
        self.draw_figures(&mut pass);
        // The rectangle is the camera's screen; the targets may be a frame behind a resize.
        let Some([x, y, width, height]) = self.layer_rect else {
            return;
        };
        let (width, height) = (
            width.min(size[0].saturating_sub(x)),
            height.min(size[1].saturating_sub(y)),
        );
        if width == 0 || height == 0 {
            return;
        }
        pass.set_pipeline(&self.aa.composite);
        pass.set_bind_group(0, &layer.composite_group, &[]);
        pass.set_scissor_rect(x, y, width, height);
        pass.draw(0..3, 0..1);
    }

    /// The shadow pipeline shares the main pass's figure and joint bindings.
    pub(crate) fn figure_layout(&self) -> &wgpu::BindGroupLayout {
        &self.figure_layout
    }

    /// The shadow pass uses only the position, joint and weight streams.
    pub(crate) fn draw_shadow(&self, pass: &mut wgpu::RenderPass<'_>) {
        let crowd = self.drawn.len() > 6;
        for state in self
            .drawn
            .values()
            .filter(|s| s.in_take && (!crowd || s.visible))
        {
            let Some(Slot::Ready(character)) = self.characters.get(&state.character) else {
                continue;
            };
            pass.set_bind_group(1, &state.group, &[]);
            for (slot, stream) in [0, 4, 5].into_iter().enumerate() {
                pass.set_vertex_buffer(slot as u32, character.vertices[stream].slice(..));
            }
            if let Some(closed) = &state.closed {
                pass.set_vertex_buffer(0, closed.positions.slice(..));
            }
            pass.set_index_buffer(character.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..character.index_count, 0, 0..1);
            for weapon in state.weapons.iter().filter(|w| w.active_this_frame) {
                let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&weapon.mesh_id) else {
                    continue;
                };
                pass.set_bind_group(1, &weapon.group, &[]);
                for (slot, stream) in [0, 4, 5].into_iter().enumerate() {
                    pass.set_vertex_buffer(slot as u32, mesh.vertices[stream].slice(..));
                }
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        }
    }

    /// Draws every modelled figure and its attached rigid weapons with the pass's active pipeline.
    fn draw_figures(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, &self.camera_group, &[]);
        for state in self.drawn.values().filter(|s| s.visible) {
            let Some(Slot::Ready(character)) = self.characters.get(&state.character) else {
                continue;
            };
            pass.set_bind_group(1, &character.pictures, &[]);
            pass.set_bind_group(2, &state.group, &[]);
            for (slot, buffer) in character.vertices.iter().enumerate() {
                pass.set_vertex_buffer(slot as u32, buffer.slice(..));
            }
            if let Some(closed) = &state.closed {
                pass.set_vertex_buffer(0, closed.positions.slice(..));
                pass.set_vertex_buffer(1, closed.normals.slice(..));
            }
            pass.set_index_buffer(character.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..character.index_count, 0, 0..1);

            for weapon in &state.weapons {
                if !weapon.active_this_frame {
                    continue;
                }
                let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&weapon.mesh_id) else {
                    continue;
                };
                pass.set_bind_group(1, &mesh.pictures, &[]);
                pass.set_bind_group(2, &weapon.group, &[]);
                for (slot, buffer) in mesh.vertices.iter().enumerate() {
                    pass.set_vertex_buffer(slot as u32, buffer.slice(..));
                }
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
        }
    }

    /// The figures' layer `size` pixels.
    fn new_layer(&self, size: [u32; 2], scene_depth: &wgpu::TextureView) -> Layer {
        let resolved = layer_view(&self.device, size, &LAYER_RESOLVED);
        let composite_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield models layer composite"),
            layout: &self.aa.composite_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolved),
            }],
        });
        let scene_depth_group =
            scene_depth_bind_group(&self.device, &self.aa.scene_depth_layout, scene_depth);
        Layer {
            size,
            scene_depth: scene_depth.clone(),
            colour: layer_view(&self.device, size, &LAYER_COLOUR),
            depth: layer_view(&self.device, size, &LAYER_DEPTH),
            resolved,
            composite_group,
            scene_depth_group,
        }
    }
}

fn scene_depth_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    scene_depth: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("battlefield models scene depth"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(scene_depth),
        }],
    })
}

/// A pass over the scene's colour, velocity and depth in `targets`, keeping what they hold.
fn begin_scene_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    label: &str,
    targets: &DrawTargets<'_>,
) -> wgpu::RenderPass<'encoder> {
    let kept = wgpu::Operations {
        load: wgpu::LoadOp::Load,
        store: wgpu::StoreOp::Store,
    };
    let attachment = |view| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: kept,
        })
    };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[attachment(targets.colour), attachment(targets.velocity)],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: targets.depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// The format of a layer target holding `kind`: the scene's own.
fn layer_format(kind: LayerKind) -> wgpu::TextureFormat {
    match kind {
        LayerKind::Colour => SCENE_FORMAT,
        LayerKind::Depth => countersplat_render::DEPTH_FORMAT,
    }
}

/// A view of a new texture for the layer's `target`, `size` pixels.
fn layer_view(device: &wgpu::Device, size: [u32; 2], target: &LayerTarget) -> wgpu::TextureView {
    let read = if target.sampled {
        wgpu::TextureUsages::TEXTURE_BINDING
    } else {
        wgpu::TextureUsages::empty()
    };
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(target.label),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: target.samples,
            dimension: wgpu::TextureDimension::D2,
            format: layer_format(target.kind),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | read,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn clock_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0.0, |clock| clock.now())
}

/// A linear RGBA8 picture array of `layers` layers with its mips, for data (normals, roughness).
fn linear_array(device: &wgpu::Device, size: [u32; 2], layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("battlefield model material"),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: mip_levels(size),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// A colour target written whole, unblended.
fn written(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

/// A colour target left as it is.
fn masked(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::empty(),
    })
}

/// A skinned figures' pipeline: six vertex streams (position, normal, tangent, uv, joints,
/// weights), opaque through `fragment` into `targets` of `samples` samples, depth-tested and
/// written.
fn skinned_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    fragment: &str,
    targets: &[Option<wgpu::ColorTargetState>],
    samples: u32,
) -> wgpu::RenderPipeline {
    let attributes = [
        wgpu::vertex_attr_array![0 => Float32x3],
        wgpu::vertex_attr_array![1 => Float32x3],
        wgpu::vertex_attr_array![5 => Float32x4],
        wgpu::vertex_attr_array![2 => Float32x2],
        wgpu::vertex_attr_array![3 => Uint16x4],
        wgpu::vertex_attr_array![4 => Float32x4],
    ];
    let strides = [12, 12, 16, 8, 8, 16];
    let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = attributes
        .iter()
        .zip(strides)
        .map(|(attributes, array_stride)| {
            Some(wgpu::VertexBufferLayout {
                array_stride,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            })
        })
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_model"),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: countersplat_render::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

/// The anti-aliased figures' pipelines, from the figures' `shader` and its three bind group
/// layouts (camera, pictures, figure).
fn aa_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    figure_layouts: [&wgpu::BindGroupLayout; 3],
) -> AaPipelines {
    let picture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let scene_depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("battlefield models scene depth"),
        entries: &[picture(0, wgpu::TextureSampleType::Depth)],
    });
    let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("battlefield models layer composite"),
        entries: &[picture(
            0,
            wgpu::TextureSampleType::Float { filterable: false },
        )],
    });
    let [camera, pictures, figure] = figure_layouts;
    let layer_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("battlefield models layer"),
        bind_group_layouts: &[
            Some(camera),
            Some(pictures),
            Some(figure),
            Some(&scene_depth_layout),
        ],
        immediate_size: 0,
    });
    let motion_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("battlefield models motion"),
        bind_group_layouts: &[Some(camera), Some(pictures), Some(figure)],
        immediate_size: 0,
    });
    let layer = skinned_pipeline(
        device,
        shader,
        &layer_layout,
        "fs_model_layer",
        &[written(layer_format(LAYER_COLOUR.kind))],
        LAYER_COLOUR.samples,
    );
    let motion = skinned_pipeline(
        device,
        shader,
        &motion_layout,
        "fs_model_motion",
        &[masked(SCENE_FORMAT), written(VELOCITY_FORMAT)],
        1,
    );
    let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("battlefield models layer composite"),
        source: wgpu::ShaderSource::Wgsl(LAYER_SHADER.into()),
    });
    let composite_pipeline_layout =
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield models layer composite"),
            bind_group_layouts: &[Some(&composite_layout)],
            immediate_size: 0,
        });
    let premultiplied = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("battlefield models layer composite"),
        layout: Some(&composite_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &composite_shader,
            entry_point: Some("vs_layer"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &composite_shader,
            entry_point: Some("fs_layer"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: premultiplied,
                        alpha: premultiplied,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                masked(VELOCITY_FORMAT),
            ],
        }),
        primitive: wgpu::PrimitiveState::default(),
        // In the motion pass, which keeps the scene's depth: the layer is already hidden by it.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: countersplat_render::DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    AaPipelines {
        layer,
        motion,
        composite,
        scene_depth_layout,
        composite_layout,
    }
}

/// Reads the manifest, the conventions it names and every standard clip.
async fn load_shared(previews: bool) -> Result<Shared, String> {
    let manifest: ModelManifest = fetch::json(&model_file_address(MODELS_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    let conventions = fetch::bytes(&model_file_address(&manifest.skeletons))
        .await
        .map_err(|error| error.to_string())?;
    let conventions = Conventions::from_json(&conventions).map_err(|error| error.to_string())?;
    let mut clips = BTreeMap::new();
    for (id, entry) in &manifest.clips {
        // The creator exposes preview takes. Battle never queues them.
        if !previews && id.starts_with("preview_") {
            continue;
        }
        let json = fetch::bytes(&model_file_address(&entry.file))
            .await
            .map_err(|error| error.to_string())?;
        let clip = StandardClip::from_json(&json).map_err(|error| format!("{id}: {error}"))?;
        clips.insert(id.clone(), clip);
    }
    if let Err(error) = crate::performance::library() {
        web_sys::console::warn_1(&format!("Battle motion database unavailable: {error}").into());
    }
    Ok(Shared {
        manifest,
        conventions,
        clips,
    })
}

/// Reads a rigged `.glb` at same-origin `address`, profiles it by `convention`, repairs its skin
/// weights (`RiggedModel::repair_skin`), and decodes its base colour and material textures.
async fn load_glb(address: &str, convention: &df_rig::Convention) -> Result<Decoded, String> {
    let glb = fetch::bytes(address)
        .await
        .map_err(|error| error.to_string())?;
    let mut model = RiggedModel::from_glb(&glb).map_err(|error| error.to_string())?;
    let profile = RigProfile::new(&model.rig, convention).map_err(|error| error.to_string())?;
    // Auto-rigged weights leak across limbs (an I-pose hand onto its thigh, thigh to thigh):
    // every rig is repaired anatomically before it is skinned on the GPU.
    crate::battle_cast::release_mantle(&mut model, address);
    model.repair_skin(&profile);
    let picture = match &model.mesh.base_colour {
        Some(picture) => Some(decode(picture, None).await?),
        None => None,
    };
    let material = decode_pbr_material(
        model.mesh.normal_map.as_ref(),
        model.mesh.metallic_roughness.as_ref(),
        model.mesh.occlusion_map.as_ref(),
    )
    .await?;
    let footing = footing(&model, &profile);
    Ok(Decoded {
        model,
        profile,
        convention: convention.clone(),
        picture,
        material,
        footing,
    })
}

/// Packs one 320-byte `Figure` uniform shared by skinned characters and rigid weapons.
#[allow(clippy::too_many_arguments, reason = "matches GPU figure layout")]
fn pack_figure_uniform(
    placed: &Mat4,
    before: &Mat4,
    tint: [f32; 3],
    look: &ModelLook,
    joint_count: f32,
    frame: [f32; 4],
    body: &[[f32; 4]; 5],
    pbr_factors: [f32; 4],
    emissive: [f32; 3],
    blade_light: f32,
) -> [u8; FIGURE_BYTES as usize] {
    let mut uniform_bytes = [0_u8; FIGURE_BYTES as usize];
    let mut offset = 0;
    let mut push = |values: &[f32]| {
        for value in values {
            uniform_bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            offset += 4;
        }
    };
    push(&placed.0);
    push(&before.0);
    push(&[
        tint[0],
        tint[1],
        tint[2],
        look.flash,
        look.flash_colour[0],
        look.flash_colour[1],
        look.flash_colour[2],
        look.grey,
        look.fade,
        joint_count,
        look.shimmer,
        0.0,
        frame[0],
        frame[1],
        frame[2],
        frame[3],
        look.rim[0],
        look.rim[1],
        look.rim[2],
        1.0,
    ]);
    for slot in body {
        push(slot);
    }
    push(&pbr_factors);
    push(&[emissive[0], emissive[1], emissive[2], blade_light]);
    uniform_bytes
}

fn ease_in(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn bow_timing(
    anim_state: AnimState,
    is_acting: bool,
    clip_time_s: Option<f32>,
    playing_clip: &Option<crate::models::ClipEntry>,
) -> (f32, bool) {
    if anim_state != AnimState::Ranged || !is_acting {
        return (0.0, false);
    }
    let (Some(t), Some(clip)) = (clip_time_s, playing_clip.as_ref()) else {
        return (0.5, false);
    };
    let from_s = clip.from_s.unwrap_or(0.0);
    let release = clip.release_s.unwrap_or(from_s + 0.8);
    let draw_start = from_s + 0.10 * (release - from_s);
    let is_drawing = t >= draw_start && t < release;
    let blend = ease_in((t - from_s) / (0.68 * (release - from_s)).max(0.05))
        * (1. - ease_in((t - release - 0.14) / 0.56));
    (blend, is_drawing)
}

/// Reads and validates the starter weapon library manifest (`assets/battle/weapons/manifest.json`).
async fn load_weapon_manifest() -> Result<WeaponManifest, String> {
    let manifest: WeaponManifest = fetch::json(&weapon_file_address(WEAPON_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

/// Fetches and decodes one normalized rigid weapon `.glb` via `df_rig::RigidMesh::from_glb`.
async fn load_weapon_glb(address: &str) -> Result<DecodedWeapon, String> {
    let glb = fetch::bytes(address)
        .await
        .map_err(|error| error.to_string())?;
    let mesh = RigidMesh::from_glb(&glb).map_err(|error| error.to_string())?;
    let picture = match &mesh.base_colour {
        Some(picture) => Some(decode(picture, None).await?),
        None => None,
    };
    let material = decode_pbr_material(
        mesh.normal_map.as_ref(),
        mesh.metallic_roughness.as_ref(),
        mesh.occlusion_map.as_ref(),
    )
    .await?;
    Ok(DecodedWeapon {
        mesh,
        picture,
        material,
    })
}

/// Decodes any combination of tangent-space normal map, ORM/metallic-roughness map, and optional
/// separate occlusion map into two size-matched RGBA8 layers (`layer 0 = normal`, `layer 1 = ORM`).
async fn decode_pbr_material(
    normal_map: Option<&Picture>,
    metallic_roughness: Option<&Picture>,
    occlusion_map: Option<&Picture>,
) -> Result<Option<(Vec<u8>, Vec<u8>, [u32; 2])>, String> {
    if normal_map.is_none() && metallic_roughness.is_none() && occlusion_map.is_none() {
        return Ok(None);
    }
    let fill = |pixel: [u8; 4], size: [u32; 2]| -> Vec<u8> {
        let count = (size[0] as usize) * (size[1] as usize);
        let mut out = Vec::with_capacity(count * 4);
        for _ in 0..count {
            out.extend_from_slice(&pixel);
        }
        out
    };
    let (normal, mut mr, size) = match (normal_map, metallic_roughness) {
        (Some(n), Some(r)) => {
            let (normal, size) = decode(n, None).await?;
            let (mr, _) = decode(r, Some(size)).await?;
            (normal, mr, size)
        }
        (Some(n), None) => {
            let (normal, size) = decode(n, None).await?;
            (normal, fill(PLAIN_ROUGHNESS, size), size)
        }
        (None, Some(r)) => {
            let (mr, size) = decode(r, None).await?;
            (fill(FLAT_NORMAL, size), mr, size)
        }
        (None, None) => {
            let occ = occlusion_map.expect("checked non-empty above");
            let (_, size) = decode(occ, None).await?;
            (fill(FLAT_NORMAL, size), fill(PLAIN_ROUGHNESS, size), size)
        }
    };
    if let Some(occ) = occlusion_map {
        let (occ_bytes, _) = decode(occ, Some(size)).await?;
        let (pixels, _) = mr.as_chunks_mut::<4>();
        let (occlusion, _) = occ_bytes.as_chunks::<4>();
        for (dst, src) in pixels.iter_mut().zip(occlusion) {
            dst[0] = src[0];
        }
    }
    Ok(Some((normal, mr, size)))
}

/// `picture` decoded by the browser into RGBA8 as stored (no colour conversion), at `size` or at
/// most `MOST_TEXTURE_PX` a side.
async fn decode(picture: &Picture, size: Option<[u32; 2]>) -> Result<(Vec<u8>, [u32; 2]), String> {
    let refused = |what: &str| format!("the browser could not decode a model picture ({what})");
    let window = web_sys::window().ok_or_else(|| refused("no window"))?;
    let kind = match picture.kind {
        PictureKind::Png => "image/png",
        PictureKind::Jpeg => "image/jpeg",
        PictureKind::Webp => "image/webp",
    };
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(picture.bytes.as_slice()));
    let options = BlobPropertyBag::new();
    options.set_type(kind);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options)
        .map_err(|_| refused("blob"))?;
    let raw = ImageBitmapOptions::new();
    raw.set_color_space_conversion(ColorSpaceConversion::None);
    raw.set_premultiply_alpha(PremultiplyAlpha::None);
    let promise = window
        .create_image_bitmap_with_blob_and_image_bitmap_options(&blob, &raw)
        .map_err(|_| refused("bitmap"))?;
    let bitmap: ImageBitmap = JsFuture::from(promise)
        .await
        .map_err(|_| refused(kind))?
        .dyn_into()
        .map_err(|_| refused("bitmap"))?;
    let (width, height) = (bitmap.width(), bitmap.height());
    let shrink = (f64::from(MOST_TEXTURE_PX) / f64::from(width.max(height).max(1))).min(1.0);
    let size = size.unwrap_or([
        ((f64::from(width) * shrink).round() as u32).max(1),
        ((f64::from(height) * shrink).round() as u32).max(1),
    ]);
    let canvas = OffscreenCanvas::new(size[0], size[1]).map_err(|_| refused("canvas"))?;
    let context: OffscreenCanvasRenderingContext2d = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|context| context.dyn_into().ok())
        .ok_or_else(|| refused("canvas"))?;
    context
        .draw_image_with_image_bitmap_and_dw_and_dh(
            &bitmap,
            0.0,
            0.0,
            f64::from(size[0]),
            f64::from(size[1]),
        )
        .map_err(|_| refused("draw"))?;
    bitmap.close();
    let pixels = context
        .get_image_data(0.0, 0.0, f64::from(size[0]), f64::from(size[1]))
        .map_err(|_| refused("pixels"))?;
    Ok((pixels.data().0, size))
}

fn walk_steps(duration: f32) -> usize {
    (duration * 240.0).ceil().clamp(1., 512.) as usize
}

impl Character {
    fn cloth_rig(
        &self,
        worlds: &[Mat4],
        placed: Mat4,
        grounded: [f32; 3],
        heading: f32,
        height_m: f32,
    ) -> crate::cloth_mesh::BodyRigFrame {
        let character = self;
        let mut bones = [None; df_rig::BONE_COUNT];
        for bone in StandardBone::ALL {
            if let Some(node) = character.profile.node(bone)
                && let Some(world) = worlds.get(node)
            {
                let p = placed.transform_point(world.translation());
                bones[bone.index()] = Some(p.to_array());
            }
        }

        crate::cloth_mesh::BodyRigFrame::from_bones(&bones, grounded, heading, height_m)
    }
    fn fit_cloth(
        &self,
        cloth_rig: &mut crate::cloth_mesh::BodyRigFrame,
        joints: &[[f32; 16]],
        placed: Mat4,
    ) {
        let character = self;
        let arm_roots = [
            character.profile.node(StandardBone::LeftUpperArm),
            character.profile.node(StandardBone::RightUpperArm),
        ];
        let arms: Vec<bool> = character
            .model
            .skin
            .joints
            .iter()
            .map(|&joint| {
                std::iter::successors(Some(joint), |&node| character.model.rig.parent(node))
                    .any(|node| arm_roots.contains(&Some(node)))
            })
            .collect();
        cloth_rig.fit_surface(&character.model.mesh, joints, placed, &arms);
    }
}
