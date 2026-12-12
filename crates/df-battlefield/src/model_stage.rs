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
use df_rig::{
    BowAimInput, Conventions, Mat4, Picture, PictureKind, Quat, RigProfile, RiggedModel, RigidMesh,
    SocketFrame, StandardClip, Transform, TwoBoneIkConfig, Vec3, WeaponSocket, solve_bow_aim,
    solve_two_bone_arm_ik, solve_two_hand_chord, wielder_weapon_scale,
};

use crate::aa::{
    self, AaMode, LAYER_CLEAR, LAYER_COLOUR, LAYER_DEPTH, LAYER_RESOLVED, LayerKind, LayerTarget,
};
use crate::animator::{
    Animator, BodyAnchors, FigureInput, Footing, Pace, aim_turn_for, body_anchors, change_entry,
    failure_entry, figure_matrix, footing, ground_lift, hip_height_m, load_entry, move_pace_for,
    release_hand, release_ms_for, release_pose_for,
};
use crate::camera::CameraFrame;
use crate::controls::{ControlPanel, Toggle};
use crate::fetch;
use crate::figures::{Pose, heights, label_over_head};
use crate::models::{AnimProfile, AnimState, CharacterEntry, ModelManifest};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::vfx_stage::{DrawTargets, ModelLook, mip_levels, sprite_array, write_layer};
use crate::weapons::{
    BowstringDraw, LoadoutContext, LoadoutStance, WeaponAnchors, WeaponManifest, WeaponSlotKind,
    WeaponTrail, WeaponUseMode, resolve_loadout_placements,
};
use crate::wire::{
    CreatureSize, CueView, MODELS_MANIFEST_FILE, VfxLogEntry, WEAPON_MANIFEST_FILE, WeaponLoadout,
    model_file_address, weapon_file_address,
};

const SHADER: &str = include_str!("model.wgsl");
/// The figures' layer laid over the scene (`aa`).
const LAYER_SHADER: &str = include_str!("aa.wgsl");
/// The camera uniform: two matrices, the eye and clock, the view's size.
const CAMERA_BYTES: u64 = 160;
/// A figure's uniform: two matrices, the tint, the flash, the looks, its body frame, its rim and
/// its body looks.
const FIGURE_BYTES: u64 = 288;
/// The normal map and roughness of a model without them: flat, fairly rough, not metal.
const FLAT_NORMAL: [u8; 4] = [128, 128, 255, 255];
const PLAIN_ROUGHNESS: [u8; 4] = [255, 200, 0, 255];
/// The largest base colour picture kept on the GPU, in pixels a side (4 MB, 5.3 with its mips).
const MOST_TEXTURE_PX: u32 = 1024;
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
}

/// A rigid weapon mesh on the GPU sharing `model.wgsl`'s 6-stream vertex layout and 1-joint
/// identity skinning buffer (`self.weapon_joints`).
struct WeaponMeshGpu {
    base_colour_factor: [f32; 4],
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
    stance: LoadoutStance,
    active_attack_id: Option<String>,
    aim_target_id: Option<String>,
}

/// One weapon instance drawn on a modelled figure this frame.
struct WeaponInstanceGpu {
    slot: WeaponSlotKind,
    mesh_id: String,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    previous: Option<Mat4>,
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
    base_colour_factor: [f32; 4],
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

/// A modelled figure's GPU state.
struct Drawn {
    character: String,
    uniform: wgpu::Buffer,
    joints: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// Its placement and joints on the last frame, for its motion.
    previous: Option<(Mat4, Vec<[f32; 16]>)>,
    /// The world sphere its posed body and weapons stay in this frame (centre, radius in metres).
    reach: ([f32; 3], f32),
    /// Rigid weapon attachments bound to this figure's sockets.
    weapons: Vec<WeaponInstanceGpu>,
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
    pub look: ModelLook,
    /// Closed SRD 5.2.1 weapon, shield, and focus loadout attached via `df-rig` sockets.
    pub loadout: Option<&'a WeaponLoadout>,
    /// Optional world-space target chest position for `BowAimSolver` during ranged shots.
    pub aim_target: Option<[f32; 3]>,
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
    layer: Option<Layer>,
    /// Where the figures are on the screen this frame (`aa::screen_rect`).
    layer_rect: Option<[u32; 4]>,
    /// How far an idle figure's breath runs ahead of the stage's clock (`set_breath`).
    breath_ms: f64,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    picture_layout: wgpu::BindGroupLayout,
    figure_layout: wgpu::BindGroupLayout,
    /// Shared 1-joint identity storage buffer (`[I, I]`, 128 bytes) for rigid weapon meshes.
    weapon_joints: wgpu::Buffer,
    sampler: wgpu::Sampler,
    inbox: Rc<RefCell<Inbox>>,
    shared: Option<Shared>,
    weapon_manifest: Option<WeaponManifest>,
    /// The art ids the battle's figures have, whose characters are loaded once the manifest is.
    wanted: BTreeSet<String>,
    /// Custom per-hero `.glb` URLs mapped to their target standing height in metres.
    wanted_custom: BTreeMap<String, f32>,
    /// Starter weapon mesh ids needed by active combatants.
    wanted_weapons: BTreeSet<String>,
    characters: BTreeMap<String, Slot>,
    weapons: BTreeMap<String, WeaponSlot>,
    animators: BTreeMap<String, Animator>,
    loadout_states: BTreeMap<String, LoadoutState>,
    drawn: BTreeMap<String, Drawn>,
    /// Each drawn figure's posed hands, chest and head this frame, and where its name plate
    /// points (`figures::label_over_head`).
    anchors: BTreeMap<String, BodyAnchors>,
    /// Each armed figure's live primary weapon anchors (grip, blade base, tip) this frame.
    weapon_anchors: BTreeMap<String, WeaponAnchors>,
    /// Bounded 10-sample blade swing history per combatant for live `VfxStage` ribbons.
    weapon_trails: BTreeMap<String, WeaponTrail>,
    /// Live world-space bowstring endpoints for archers carrying an active bow.
    bowstrings: BTreeMap<String, BowstringDraw>,
    plates: BTreeMap<String, [f32; 3]>,
    /// Each character's anchors in its own space at each resolved motion's release
    /// (`release_pose_for`), worked out once per `(character_key, motion_log_name)`.
    releases: BTreeMap<(String, String), Option<BodyAnchors>>,
    log: Vec<VfxLogEntry>,
    locals: Vec<Transform>,
    worlds: Vec<Mat4>,
    joints: Vec<[f32; 16]>,
    joint_bytes: Vec<u8>,
}

impl ModelStage {
    /// The stage, starting to read the manifest, the conventions and the clips.
    pub fn new(device: &wgpu::Device) -> Self {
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
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield models camera"),
            entries: &[buffer(
                0,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BufferBindingType::Uniform,
            )],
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
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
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
            let shared = load_shared().await;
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
            layer: None,
            layer_rect: None,
            breath_ms: 0.0,
            camera,
            camera_group,
            picture_layout,
            figure_layout,
            weapon_joints,
            sampler,
            inbox,
            shared: None,
            weapon_manifest: None,
            wanted: BTreeSet::new(),
            wanted_custom: BTreeMap::new(),
            wanted_weapons: BTreeSet::new(),
            characters: BTreeMap::new(),
            weapons: BTreeMap::new(),
            animators: BTreeMap::new(),
            loadout_states: BTreeMap::new(),
            drawn: BTreeMap::new(),
            anchors: BTreeMap::new(),
            weapon_anchors: BTreeMap::new(),
            weapon_trails: BTreeMap::new(),
            bowstrings: BTreeMap::new(),
            plates: BTreeMap::new(),
            releases: BTreeMap::new(),
            log: Vec::new(),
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
    /// the shared conventions table is ready, scaling it to `species_id` / `size` height.
    pub fn want_custom_model(&mut self, url: &str, species_id: Option<&str>, size: CreatureSize) {
        let target_height_m = species_id
            .and_then(|species| heights().species_m(species, size))
            .unwrap_or_else(|| heights().size_m(size));
        let is_new = !self.wanted_custom.contains_key(url);
        self.wanted_custom.insert(url.to_owned(), target_height_m);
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
                Ok(decoded) => {
                    self.log
                        .push(load_entry(&format!("weapon:{mesh_id}"), 1, now_ms, load_ms));
                    WeaponSlot::Ready(Box::new(self.upload_weapon(device, queue, decoded)))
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
                            self.wanted_custom
                                .get(url)
                                .copied()
                                .unwrap_or(decoded.footing.height)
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
            base_colour_factor: mesh.base_colour_factor,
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
            let address = weapon_file_address(&entry.file);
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
            base_colour_factor: mesh.base_colour_factor,
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
            pictures,
        }
    }

    /// Updates a combatant's active weapon stance and aim target when a feed cue arrives.
    pub fn note_cue(&mut self, actor_id: &str, cue: &CueView, target_id: Option<&str>) {
        let entry = self
            .loadout_states
            .entry(actor_id.to_owned())
            .or_insert(LoadoutState {
                stance: LoadoutStance::Melee,
                active_attack_id: None,
                aim_target_id: None,
            });
        entry.stance = LoadoutStance::from_cue(cue, entry.stance);
        if let Some(attack) = &cue.attack {
            entry.active_attack_id = Some(attack.clone());
        }
        if let Some(target) = target_id {
            entry.aim_target_id = Some(target.to_owned());
        }
    }

    /// The live world-space VFX anchors (grip, blade base, tip) of `id`'s primary active weapon.
    pub fn weapon_anchors(&self, id: &str) -> Option<WeaponAnchors> {
        self.weapon_anchors.get(id).copied()
    }

    /// Live blade swing histories for all swinging armed combatants.
    pub fn weapon_trails(&self) -> &BTreeMap<String, WeaponTrail> {
        &self.weapon_trails
    }

    /// Live bowstring world-space endpoints for all archers holding a bow.
    pub fn bowstrings(&self) -> &BTreeMap<String, BowstringDraw> {
        &self.bowstrings
    }

    /// The combatant id `actor_id` last aimed a cue at, when known.
    pub fn aim_target_id(&self, actor_id: &str) -> Option<&str> {
        self.loadout_states
            .get(actor_id)
            .and_then(|state| state.aim_target_id.as_deref())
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
            .map_or_else(
                || profile.clone(),
                |entry| profile.with_species_fallback(&entry.species),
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

    /// The anti-aliasing drawn: the mode asked for once the browser accepted its pipelines.
    fn aa_mode(&self) -> AaMode {
        match self.aa_check {
            PipelineCheck::Valid => self.aa_mode,
            PipelineCheck::Pending | PipelineCheck::Invalid => AaMode::Off,
        }
    }

    /// Runs idle figures' breath `breath_ms` ahead of the stage's clock: while the battle is
    /// paused its clock stands still and they keep breathing (`pause::PauseClock::breath_ms`).
    pub fn set_breath(&mut self, breath_ms: f64) {
        self.breath_ms = breath_ms;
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
        action: (AnimState, u64),
        base: [f32; 3],
        heading: f32,
    ) -> Option<[f32; 3]> {
        let (art, model_url) = target;
        let (state, variant_index) = action;
        let name = self.character_key(art, model_url)?;
        let effective = self.effective_profile(&name, profile);
        let shared = self.shared.as_ref()?;
        let Some(Slot::Ready(character)) = self.characters.get(&name) else {
            return None;
        };
        let motion_key = shared
            .manifest
            .resolve_for(&effective, state, variant_index)?
            .motion
            .log_name();
        // A bow is drawn side-on: the figure stands turned off its aim (`aim_turn_for`).
        let turned = heading + aim_turn_for(&shared.manifest, &effective, state, variant_index);
        let own = *self
            .releases
            .entry((name, motion_key))
            .or_insert_with(|| {
                let pose = release_pose_for(
                    &shared.manifest,
                    &shared.clips,
                    character.profile.bind_pose(),
                    &effective,
                    state,
                    variant_index,
                )?;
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
        animator.set_profile(&shared.manifest, effective, at_ms);
        animator.act_variant(state, at_ms, variant_index);
    }

    /// Poses and places this frame's modelled `figures` at `now_ms`; the others are forgotten.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        figures: &[ModelInput<'_>],
        now_ms: f64,
    ) {
        if self.shared.is_none() || self.pipeline_check != PipelineCheck::Valid {
            return;
        }
        let mode = self.aa_mode();
        if self.aa_check != PipelineCheck::Pending && self.aa_logged != Some(mode) {
            self.aa_logged = Some(mode);
            self.log.push(mode.log_entry(now_ms));
        }
        let mut old_drawn = std::mem::take(&mut self.drawn);
        self.weapon_anchors.clear();
        self.bowstrings.clear();
        let mut new_weapon_requests: Vec<String> = Vec::new();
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
            for change in animator.update(&shared.manifest, &shared.clips, &input, now_ms) {
                self.log.push(change_entry(figure.id, &change));
            }
            let anim_state = animator.state();
            let is_acting = animator.is_acting(now_ms);
            let clip_time_s = animator.action_clip_time_s(now_ms);
            let playing_clip = animator.playing_clip().cloned();
            let pose = animator.pose_breathing(
                &shared.clips,
                character.profile.bind_pose(),
                now_ms,
                self.breath_ms,
            );
            let rig = &character.model.rig;
            character.profile.pose_locals(rig, &pose, &mut self.locals);
            rig.world_matrices(&self.locals, &mut self.worlds);
            // A figure keeps its feet, or once fallen by a clip its back, on its base whatever
            // its clip's rig was; the procedural lying places itself.
            let mut base = figure.base;
            if animator.lie_share() == 0.0 {
                let fallen = figure.pose != Pose::Standing;
                let lift =
                    ground_lift(&character.profile, &self.worlds, &character.footing, fallen);
                base[1] += lift * character.scale;
            }
            let heading = animator.heading().unwrap_or(figure.heading);
            let placed = figure_matrix(
                base,
                heading,
                character.scale,
                &character.footing,
                animator.lie_share(),
            );
            let figure_rot = placed.rotation_quat();
            let height_m = character.footing.height * character.scale;
            let wielder_scale = wielder_weapon_scale(height_m);

            let placements = figure.loadout.map(|loadout| {
                let state = self
                    .loadout_states
                    .entry(figure.id.to_owned())
                    .or_insert_with(|| LoadoutState {
                        stance: LoadoutStance::initial_for(&effective, loadout),
                        active_attack_id: None,
                        aim_target_id: None,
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

            // Optional zero-iteration analytic 2-bone left-arm IK for short-hilted two-handed
            // weapons (`TwoHandedBlade`, 2H `Crossbow`), run BEFORE `skin.joint_matrices`.
            if let (Some(placements), Some(manifest)) = (&placements, &self.weapon_manifest)
                && let Some(primary) = placements
                    .iter()
                    .find(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
                && let Some(resolved) = manifest.resolve(&primary.weapon_id)
                && resolved.meta.clamp_offhand_ik
                && let Some(secondary_grip_m) = resolved.meta.secondary_grip_m
            {
                let right = character.profile.socket_frame(
                    WeaponSocket::RightHand,
                    &self.worlds,
                    &placed,
                    figure_rot,
                );
                let left = character.profile.socket_frame(
                    WeaponSocket::LeftHand,
                    &self.worlds,
                    &placed,
                    figure_rot,
                );
                if let (Some(right), Some(left)) = (right, left) {
                    let chord = solve_two_hand_chord(right, left, secondary_grip_m);
                    let total_scale = wielder_scale * resolved.length_scale;
                    let target_palm = chord.origin
                        + chord.rotation.rotate(Vec3::UP) * (secondary_grip_m * total_scale);
                    let _ = solve_two_bone_arm_ik(
                        rig,
                        &character.profile,
                        &mut self.locals,
                        &mut self.worlds,
                        &placed,
                        target_palm,
                        TwoBoneIkConfig::default(),
                    );
                }
            }

            character
                .model
                .skin
                .joint_matrices(&self.worlds, &mut self.joints);
            if let Some(anchors) = body_anchors(&character.profile, &self.worlds, &placed) {
                let crown = character.footing.crown * character.scale;
                let plate = label_over_head(anchors.head, crown);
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
            let (before, joints_before) = match &state.previous {
                Some((before, joints_before)) => (*before, joints_before.as_slice()),
                None => (placed, self.joints.as_slice()),
            };
            let look = &figure.look;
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
            let reach_centre = [base[0], base[1] + height_m * 0.5, base[2]];
            let mut reach_radius = height_m * REACH_HEIGHTS;

            for instance in &mut state.weapons {
                instance.active_this_frame = false;
            }
            if let (Some(placements), Some(manifest)) = (placements, &self.weapon_manifest) {
                let sockets = character
                    .profile
                    .socket_frames(&self.worlds, &placed, figure_rot);
                let aim_dir = Vec3::new(figure.heading.sin(), 0.0, figure.heading.cos());
                let bow_blend_and_draw =
                    bow_timing(anim_state, is_acting, clip_time_s, &playing_clip);
                for placement in placements {
                    let Some(resolved) = manifest.resolve(&placement.weapon_id) else {
                        continue;
                    };
                    let mesh_id = resolved.mesh_id.to_owned();
                    if !self.wanted_weapons.contains(&mesh_id) {
                        new_weapon_requests.push(mesh_id.clone());
                    }
                    let Some(base_frame) = sockets[placement.socket.index()] else {
                        continue;
                    };
                    let total_scale = wielder_scale * resolved.length_scale;
                    let frame = match placement.mode {
                        WeaponUseMode::TwoHanded => {
                            let right =
                                sockets[WeaponSocket::RightHand.index()].unwrap_or(base_frame);
                            let left = sockets[WeaponSocket::LeftHand.index()];
                            match (left, resolved.meta.secondary_grip_m) {
                                (Some(left), Some(sec)) => solve_two_hand_chord(right, left, sec),
                                _ => right.with_grip_cant(resolved.meta.grip_cant_deg),
                            }
                        }
                        WeaponUseMode::Bow => {
                            let left =
                                sockets[WeaponSocket::LeftHand.index()].unwrap_or(base_frame);
                            let right = sockets[WeaponSocket::RightHand.index()].unwrap_or(left);
                            let (aim_blend, is_drawing) = bow_blend_and_draw;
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
                            self.bowstrings.insert(
                                figure.id.to_owned(),
                                BowstringDraw {
                                    top: solved.string_top_world.to_array(),
                                    nock: solved.string_nock_world.to_array(),
                                    bottom: solved.string_bottom_world.to_array(),
                                    is_drawing,
                                },
                            );
                            solved.bow_frame
                        }
                        WeaponUseMode::StowedCrossedBack => {
                            let mirror = Quat::from_axis_angle(
                                Vec3::new(0.0, 0.0, 1.0),
                                -64.0_f32.to_radians(),
                            );
                            let back_out = base_frame.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
                            SocketFrame {
                                origin: base_frame.origin + back_out * 0.05,
                                rotation: (base_frame.rotation * mirror).normalized(),
                            }
                        }
                        WeaponUseMode::OneHanded => {
                            base_frame.with_grip_cant(resolved.meta.grip_cant_deg)
                        }
                        WeaponUseMode::Shield | WeaponUseMode::Stowed => base_frame,
                    };
                    let m_now = frame.matrix(total_scale);
                    let tip_world =
                        m_now.transform_point(Vec3::from_array(resolved.meta.tip_offset_m));
                    let tip_dist = (tip_world - Vec3::from_array(reach_centre)).length();
                    reach_radius = reach_radius.max(tip_dist + 0.15);

                    if placement.is_primary_active {
                        let blade_base_local =
                            resolved.meta.blade_base_m.unwrap_or([0.0, 0.12, 0.0]);
                        let blade_base_world =
                            m_now.transform_point(Vec3::from_array(blade_base_local));
                        self.weapon_anchors.insert(
                            figure.id.to_owned(),
                            WeaponAnchors {
                                grip_world_pos: frame.origin.to_array(),
                                blade_base_world_pos: blade_base_world.to_array(),
                                tip_world_pos: tip_world.to_array(),
                            },
                        );
                        if is_acting
                            && matches!(
                                anim_state,
                                AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
                            )
                        {
                            let trail = self.weapon_trails.entry(figure.id.to_owned()).or_default();
                            trail.push(blade_base_world.to_array(), tip_world.to_array(), now_ms);
                        }
                    }

                    let Some(WeaponSlot::Ready(weapon_gpu)) = self.weapons.get(&mesh_id) else {
                        continue;
                    };
                    let existing_idx = state
                        .weapons
                        .iter()
                        .position(|instance| instance.slot == placement.slot);
                    let idx = match existing_idx {
                        Some(idx) => {
                            if let Some(inst) = state.weapons.get_mut(idx)
                                && inst.mesh_id != mesh_id
                            {
                                inst.mesh_id = mesh_id;
                                inst.previous = None;
                            }
                            idx
                        }
                        None => {
                            let idx = state.weapons.len();
                            state.weapons.push(self.new_weapon_instance(
                                device,
                                placement.slot,
                                mesh_id,
                            ));
                            idx
                        }
                    };
                    let Some(instance) = state.weapons.get_mut(idx) else {
                        continue;
                    };
                    let m_prev = instance.previous.unwrap_or(m_now);
                    let w_factor = weapon_gpu.base_colour_factor;
                    let w_tint: [f32; 3] =
                        std::array::from_fn(|channel| look.tint[channel] * w_factor[channel]);
                    let blade_span = resolved.meta.length_m.max(0.1);
                    let weapon_uniform = pack_figure_uniform(
                        &m_now,
                        &m_prev,
                        w_tint,
                        look,
                        1.0,
                        [0.0, 0.0, 0.0, 1.0 / blade_span],
                        &[[0.0; 4]; 5],
                    );
                    queue.write_buffer(&instance.uniform, 0, &weapon_uniform);
                    instance.previous = Some(m_now);
                    instance.active_this_frame = true;
                }
            }
            if let Some(trail) = self.weapon_trails.get_mut(figure.id) {
                trail.prune(now_ms, 170.0);
            }
            state.reach = (reach_centre, reach_radius);
            self.drawn.insert(key, state);
        }
        if !new_weapon_requests.is_empty() {
            for mesh_id in new_weapon_requests {
                self.wanted_weapons.insert(mesh_id);
            }
            self.request_weapons();
        }
        self.animators.retain(|id, _| self.drawn.contains_key(id));
        self.loadout_states
            .retain(|id, _| self.drawn.contains_key(id));
        self.anchors.retain(|id, _| self.drawn.contains_key(id));
        self.weapon_anchors
            .retain(|id, _| self.drawn.contains_key(id));
        self.weapon_trails
            .retain(|id, trail| self.drawn.contains_key(id) && !trail.samples().is_empty());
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
            uniform,
            joints: joint_buffer,
            group,
            previous: None,
            reach: ([0.0; 3], 0.0),
            weapons: Vec::new(),
        }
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
        self.layer_rect = aa::screen_rect(
            &view_projection,
            self.drawn.values().map(|state| state.reach),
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
        if self.aa_mode() == AaMode::Off {
            self.layer = None;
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

    /// Draws every modelled figure and its attached rigid weapons with the pass's active pipeline.
    fn draw_figures(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, &self.camera_group, &[]);
        for state in self.drawn.values() {
            let Some(Slot::Ready(character)) = self.characters.get(&state.character) else {
                continue;
            };
            pass.set_bind_group(1, &character.pictures, &[]);
            pass.set_bind_group(2, &state.group, &[]);
            for (slot, buffer) in character.vertices.iter().enumerate() {
                pass.set_vertex_buffer(slot as u32, buffer.slice(..));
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
async fn load_shared() -> Result<Shared, String> {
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
        let json = fetch::bytes(&model_file_address(&entry.file))
            .await
            .map_err(|error| error.to_string())?;
        let clip = StandardClip::from_json(&json).map_err(|error| format!("{id}: {error}"))?;
        clips.insert(id.clone(), clip);
    }
    Ok(Shared {
        manifest,
        conventions,
        clips,
    })
}

/// Reads a rigged `.glb` at same-origin `address`, profiles it by `convention`, and decodes its
/// base colour and material textures.
async fn load_glb(address: &str, convention: &df_rig::Convention) -> Result<Decoded, String> {
    let glb = fetch::bytes(address)
        .await
        .map_err(|error| error.to_string())?;
    let model = RiggedModel::from_glb(&glb).map_err(|error| error.to_string())?;
    let profile = RigProfile::new(&model.rig, convention).map_err(|error| error.to_string())?;
    let picture = match &model.mesh.base_colour {
        Some(picture) => Some(decode(picture, None).await?),
        None => None,
    };
    let material = match (&model.mesh.normal_map, &model.mesh.metallic_roughness) {
        (Some(normal), Some(roughness)) => {
            let (normal, size) = decode(normal, None).await?;
            let (roughness, _) = decode(roughness, Some(size)).await?;
            Some((normal, roughness, size))
        }
        _ => None,
    };
    let footing = footing(&model, &profile);
    Ok(Decoded {
        model,
        profile,
        picture,
        material,
        footing,
    })
}

/// Packs one 288-byte `Figure` uniform shared by skinned characters and rigid weapons.
fn pack_figure_uniform(
    placed: &Mat4,
    before: &Mat4,
    tint: [f32; 3],
    look: &ModelLook,
    joint_count: f32,
    frame: [f32; 4],
    body: &[[f32; 4]; 5],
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
    uniform_bytes
}

/// Computes `(aim_blend, is_drawing)` for an active bow during `AnimState::Ranged`.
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
    let draw_start = from_s + 0.15;
    let is_drawing = t >= draw_start && t < release;
    let blend = if t < release {
        ((t - from_s) / (release - from_s).max(0.05)).clamp(0.0, 1.0)
    } else {
        let end = clip.to_s.unwrap_or(release + 0.6);
        (1.0 - (t - release) / (end - release).max(0.05)).clamp(0.0, 1.0)
    };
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
    let material = match (&mesh.normal_map, &mesh.metallic_roughness) {
        (Some(normal), Some(roughness)) => {
            let (normal, size) = decode(normal, None).await?;
            let (roughness, _) = decode(roughness, Some(size)).await?;
            Some((normal, roughness, size))
        }
        _ => None,
    };
    Ok(DecodedWeapon {
        mesh,
        picture,
        material,
    })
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
