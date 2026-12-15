//! The effects, missiles and figure sprites on the GPU. It loads the effect library (the manifest
//! and its sprites, through `wire::path::VFX_FILE`), turns the host's cues into playing effects
//! (`vfx_play`), stands each combatant's picture on its base (`sprites`; a figure with a rigged
//! model is drawn by `model_stage` instead, and only dressed here). Sprites and missiles write
//! depth and their own motion to the velocity picture. The volume pass samples that depth,
//! blends premultiplied light over the opaque scene and leaves
//! the velocity as it is, so the blur smears only what moves. It reports each effect's start and
//! end to the host, which records them as `BATTLE vfx` lines.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use countersplat_render::camera::Mat4;

use crate::camera::CameraFrame;
use crate::feel::FeelEvent;
use crate::fetch;
use crate::figures::{Pose, Vertex};
use crate::footsteps::{FOOTSTEP_FAMILY, Footsteps, Walker};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::sprites::{Facing, Sprite, SpriteVertex, add_sprite, picture_tint, side_rim};
use crate::status::{Bearer, BodyLook, PictureLook, Status, add_shadow, add_status, body_slots};
use crate::vfx::{MAX_FAMILIES, Shader, VfxManifest};
use crate::vfx_play::{Aim, Landing, Place, ShotPreview, Staged, StagedArea, VfxPlay};
use crate::vfx_shapes::{Mask, Paint, SpellAura, SpellCast, VfxVertex, billboard};
use crate::weapons::{BladeSwingSample, BowstringDraw, WeaponSlotKind};
use crate::wire::{
    CombatantView, CreatureSize, CueKind, FeedLine, GridView, Side, VFX_MANIFEST_FILE, VfxLogEntry,
    VfxLogReport, VfxPhase, vfx_file_address, vfx_log_address,
};

const SHADER: &str = include_str!("vfx.wgsl");
/// The stage uniform: two matrices, the eye and clock, the view's size and the family table.
const STAGE_BYTES: u64 = 160 + MAX_FAMILIES as u64 * 32;
/// The most static sprite pictures the array holds.
const MOST_SPRITES: usize = 64;
/// Extra texture array layers reserved for runtime custom hero & NPC standee cutouts (`ALPHA-153`).
const DYNAMIC_STANDEE_SLOTS: u32 = 16;
/// The effects' log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 1000.0;
/// A figure's base radius for each square of the creature's space, in metres.
const BASE_RADIUS_M: f32 = 0.62;
/// The families (by id in the effect library) of a dying figure's heartbeat and of the floating
/// dust; a family the library lacks falls back to its first.
const DYING_FAMILY: &str = "blood";
const DUST_FAMILY: &str = "gold";
/// The look of a condition the library's `conditions` table gives no family.
const STATUS_FAMILY: &str = "arcane";
/// How many dust motes drift over the battle area, how high they float and how big they are.
const DUST_MOTES: u32 = 36;
const DUST_HEIGHT_M: f32 = 3.0;
const DUST_SIZE_M: f32 = 0.009;
/// How the dust drifts, in metres a second.
const DUST_DRIFT_MPS: f32 = 0.12;

/// The effect library as loaded: the manifest and each sprite's decoded picture.
pub struct Library {
    pub manifest: VfxManifest,
    /// Each art id with its RGBA8 picture, `layer_px` in size.
    pub pictures: Vec<(String, Vec<u8>)>,
}

/// Reads the effect library from the host: the manifest, then every picture it names.
pub async fn load_library() -> Result<Library, String> {
    let manifest: VfxManifest = fetch::json(&vfx_file_address(VFX_MANIFEST_FILE))
        .await
        .map_err(|error| error.to_string())?;
    manifest.validate().map_err(|error| error.to_string())?;
    let [width, height] = manifest.sprites.layer_px;
    let mut pictures = Vec::new();
    for (id, art) in manifest.sprites.art.iter().take(MOST_SPRITES) {
        let bytes = fetch::bytes(&vfx_file_address(&art.file))
            .await
            .map_err(|error| error.to_string())?;
        let picture = countersplat_assets::sog::decode_stream("figure_sprite", &bytes)
            .map_err(|error| format!("sprite {id} ({}): {error}", art.file))?;
        if (picture.width, picture.height) != (width, height) {
            return Err(format!(
                "sprite {id} ({}) is {}x{}, not {width}x{height}",
                art.file, picture.width, picture.height
            ));
        }
        pictures.push((id.clone(), picture.rgba));
    }
    Ok(Library { manifest, pictures })
}

/// One combatant's figure this frame, for its sprite.
pub struct FigureState<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub base: [f32; 3],
    pub heading: f32,
    pub size: CreatureSize,
    pub side: Side,
    pub pose: Pose,
    pub conditions: &'a [String],
    pub close: bool,
    /// Whether its rigged model stands for it (`model_stage`): it is dressed, but its sprite is
    /// not drawn.
    pub modelled: bool,
    pub travel: Option<crate::motion::Travel>,
    /// Optional custom cutout standee URL (`CombatantVisual::standee_url`).
    pub standee_url: Option<&'a str>,
    /// Whether this combatant carries custom tabletop visual metadata (suppressing hardcoded demo
    /// `hero-3`/`hero-4` overrides).
    pub has_custom_visual: bool,
}

type PendingStandee = (String, Option<Vec<u8>>);

enum DynamicStandeeSlot {
    Loading,
    Ready { layer: u32 },
    Failed,
}

/// How a modelled figure looks this frame: what its sprite would be tinted, flashed and faded by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelLook {
    pub tint: [f32; 3],
    /// How strongly it flashes now, 0 to 1, and its blow's colour (linear RGB).
    pub flash: f32,
    pub flash_colour: [f32; 3],
    pub fade: f32,
    pub grey: f32,
    /// Its rim light, its side's colour (`sprites::side_rim`).
    pub rim: [f32; 3],
    /// How strongly its edges waver (an invisible or blurred figure).
    pub shimmer: f32,
    /// The looks it wears on its body (`status::body_slots`), in `BodyLook::ALL`'s order.
    pub body: [[f32; 4]; BodyLook::COUNT],
}

/// The pictures the stage draws into: the scene, its velocity and its depth.
pub struct DrawTargets<'a> {
    pub colour: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
}

/// Where a figure's sprite stood on the last frame.
#[derive(Clone, Copy)]
struct Stood {
    base: [f32; 3],
    heading: f32,
    eye: [f32; 3],
    bob_ms: f64,
}

/// A figure kept for its sprite and its looks.
struct SpriteFigure {
    id: String,
    quadruped: bool,
    sprite: Sprite,
    /// Its looks, each with its family's index.
    statuses: Vec<(Status, u32)>,
    /// The looks it wears on its body when it is drawn as its model.
    body: [[f32; 4]; BodyLook::COUNT],
    modelled: bool,
}

pub struct VfxStage {
    preview: Option<SpellAura>,
    cast: Option<SpellCast>,
    shot: Option<ShotPreview>,
    exposure_share: f32,
    pieces: wgpu::RenderPipeline,
    depth_layout: wgpu::BindGroupLayout,
    scene_depth: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    solids: wgpu::RenderPipeline,
    sprites: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    library: Option<VfxManifest>,
    /// Each family's index in the shader's table, by family id.
    families: BTreeMap<String, u32>,
    family_table: Vec<u8>,
    tints: crate::atmosphere::spill::Tints,
    /// Each art id's layer in the sprite array.
    layers: BTreeMap<String, u32>,
    /// The sprite texture array kept alive so dynamic hero/NPC standees upload into reserved slots.
    sprite_texture: Option<wgpu::Texture>,
    layer_px: [u32; 2],
    static_layer_count: u32,
    dynamic_layers_used: u32,
    dynamic_standees: BTreeMap<String, DynamicStandeeSlot>,
    pending_standees: Rc<RefCell<Vec<PendingStandee>>>,
    play: VfxPlay,
    /// The dust the walkers kick up.
    footsteps: Footsteps,
    figures: Vec<SpriteFigure>,
    /// How far a standing picture's bob runs ahead of the stage's clock (`set_breath`).
    breath_ms: f64,
    stood: BTreeMap<String, Stood>,
    last_frame_ms: Option<f64>,
    /// The camera's eye on this frame, from `set_camera`.
    eye: [f32; 3],
    /// The battle area's level bounds (low, high), for the dust.
    area: Option<([f32; 3], [f32; 3])>,
    level: String,
    log: VfxLogReport,
    log_sent_ms: f64,
    /// The page's and the play clock's readings this frame (`set_play_clock`).
    play_clock: (f64, f64),
    /// The page's and the stage clock's readings this frame (`set_stage_clock`).
    stage_clock: (f64, f64),
    sprite_now: Vec<SpriteVertex>,
    sprite_before: Vec<[f32; 3]>,
    sprite_prev: Vec<SpriteVertex>,
    upload_bytes: Vec<u8>,
    sprite_buf: DynamicVertexBuffer,
    sprite_before_buf: DynamicVertexBuffer,
    missile_buf: DynamicVertexBuffer,
    missile_before_buf: DynamicVertexBuffer,
    piece_buf: DynamicVertexBuffer,
    /// Bowstrings exported each frame by `ModelStage`.
    bowstrings: Vec<BowstringDraw>,
    slings: Vec<crate::figures::Vertex>,
}

/// A grow-only vertex buffer reused across frames via `queue.write_buffer`.
struct DynamicVertexBuffer {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
    capacity_bytes: u64,
    used_bytes: u64,
    count: u32,
}

impl DynamicVertexBuffer {
    fn new(label: &'static str) -> Self {
        Self {
            label,
            buffer: None,
            capacity_bytes: 0,
            used_bytes: 0,
            count: 0,
        }
    }

    fn upload<const N: usize>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[[f32; N]],
        scratch: &mut Vec<u8>,
    ) {
        if vertices.is_empty() {
            self.used_bytes = 0;
            self.count = 0;
            return;
        }
        scratch.clear();
        scratch.extend(
            vertices
                .iter()
                .flatten()
                .flat_map(|value| value.to_le_bytes()),
        );
        let needed = scratch.len() as u64;
        if self.buffer.is_none() || needed > self.capacity_bytes {
            let next_capacity = needed.next_power_of_two().max(256);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: next_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity_bytes = next_capacity;
        }
        if let Some(buffer) = &self.buffer {
            queue.write_buffer(buffer, 0, scratch);
        }
        self.used_bytes = needed;
        self.count = vertices.len() as u32;
    }

    fn slice(&self) -> Option<(wgpu::BufferSlice<'_>, u32)> {
        if self.count == 0 {
            return None;
        }
        let buffer = self.buffer.as_ref()?;
        Some((buffer.slice(0..self.used_bytes), self.count))
    }
}

/// The clock an entry for the effect log was timed on: the log keeps the page's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogClock {
    /// The page's (wall time, running on through a pause).
    Page,
    /// The play clock (`pause::PauseClock::play_ms`): the page's less every pause.
    Play,
    /// The stage's, which figures and effects run on: the play clock slowed by a hit-stop.
    Stage,
}

impl VfxStage {
    pub fn new(device: &wgpu::Device, level: &str) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield vfx stage"),
            size: STAGE_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield vfx bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("battlefield sprites"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let empty = sprite_array(device, [1, 1], 1);
        let bind_group = bind(device, &layout, &uniform, &empty, &sampler);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield vfx shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield vfx pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = Pipelines {
            device,
            shader: &shader,
            layout: &pipeline_layout,
        };
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield vfx depth"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let effect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield volume pipeline"),
            bind_group_layouts: &[Some(&layout), Some(&depth_layout)],
            immediate_size: 0,
        });
        let pieces = Pipelines {
            device,
            shader: &shader,
            layout: &effect_layout,
        }
        .pieces();
        Self {
            preview: None,
            cast: None,
            shot: None,
            exposure_share: 0.0,
            pieces,
            depth_layout,
            scene_depth: None,
            solids: pipelines.solids(),
            sprites: pipelines.sprites(),
            layout,
            bind_group,
            uniform,
            sampler,
            library: None,
            families: BTreeMap::new(),
            family_table: vec![0; MAX_FAMILIES * 32],
            tints: [[0.0; 3]; MAX_FAMILIES],
            layers: BTreeMap::new(),
            sprite_texture: None,
            layer_px: [256, 384],
            static_layer_count: 0,
            dynamic_layers_used: 0,
            dynamic_standees: BTreeMap::new(),
            pending_standees: Rc::new(RefCell::new(Vec::new())),
            play: VfxPlay::default(),
            footsteps: Footsteps::default(),
            figures: Vec::new(),
            breath_ms: 0.0,
            stood: BTreeMap::new(),
            last_frame_ms: None,
            eye: [0.0; 3],
            area: None,
            level: level.to_owned(),
            log: VfxLogReport::default(),
            log_sent_ms: 0.0,
            play_clock: (0.0, 0.0),
            stage_clock: (0.0, 0.0),
            sprite_now: Vec::new(),
            sprite_before: Vec::new(),
            sprite_prev: Vec::new(),
            upload_bytes: Vec::new(),
            sprite_buf: DynamicVertexBuffer::new("battlefield sprites"),
            sprite_before_buf: DynamicVertexBuffer::new("battlefield sprites before"),
            missile_buf: DynamicVertexBuffer::new("battlefield missiles"),
            missile_before_buf: DynamicVertexBuffer::new("battlefield missiles before"),
            piece_buf: DynamicVertexBuffer::new("battlefield effects"),
            bowstrings: Vec::new(),
            slings: Vec::new(),
        }
    }

    /// Takes the play clock's reading `play_ms` while the page's reads `page_ms`, for entries
    /// timed on it.
    pub fn set_play_clock(&mut self, page_ms: f64, play_ms: f64) {
        self.play_clock = (page_ms, play_ms);
    }

    /// Takes the stage clock's reading `stage_ms` while the page's reads `page_ms`, for entries
    /// timed on it.
    pub fn set_stage_clock(&mut self, page_ms: f64, stage_ms: f64) {
        self.stage_clock = (page_ms, stage_ms);
    }

    /// `entries` timed on `clock`, put on the page's clock.
    fn on_page_clock(&self, mut entries: Vec<VfxLogEntry>, clock: LogClock) -> Vec<VfxLogEntry> {
        let (page_ms, clock_ms) = match clock {
            LogClock::Page => return entries,
            LogClock::Play => self.play_clock,
            LogClock::Stage => self.stage_clock,
        };
        VfxLogEntry::onto_page_clock(&mut entries, page_ms, clock_ms);
        entries
    }

    /// The loaded effect library's manifest.
    pub fn library(&self) -> Option<&VfxManifest> {
        self.library.as_ref()
    }

    /// Takes the loaded effect library: its family table and its sprites, in one array.
    pub fn set_library(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, library: Library) {
        let manifest = library.manifest;
        self.set_palette(&manifest);
        self.set_sprites(device, queue, manifest, library.pictures);
    }

    /// The creator draws procedural effects without allocating battle sprite sheets.
    pub fn set_palette(&mut self, manifest: &VfxManifest) {
        self.families.clear();
        self.tints.fill([0.0; 3]);
        let mut table = vec![0_u8; MAX_FAMILIES * 32];
        for (index, id) in manifest.family_order().into_iter().enumerate() {
            let family = &manifest.families[id];
            self.tints[index] = crate::atmosphere::spill::tint(family);
            let floats = [
                family.core[0],
                family.core[1],
                family.core[2],
                family.shader.index() as f32,
                family.edge[0],
                family.edge[1],
                family.edge[2],
                family.shade,
            ];
            for (slot, value) in floats.iter().enumerate() {
                let at = index * 32 + slot * 4;
                table[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            self.families.insert(id.to_owned(), index as u32);
        }
        self.family_table = table;
    }

    /// Fraction of one displayed frame over which the shutter is open.
    /// Only translucent moving spell heads need this local integration.
    pub fn set_exposure(&mut self, share: f32) {
        self.exposure_share = share;
    }

    pub fn showcase(
        &mut self,
        aura: Option<SpellAura>,
        cast: Option<SpellCast>,
        shot: Option<ShotPreview>,
    ) {
        self.shot = shot;
        self.preview = aura;
        self.cast = cast;
    }

    fn set_sprites(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        manifest: VfxManifest,
        pictures: Vec<(String, Vec<u8>)>,
    ) {
        let size = manifest.sprites.layer_px;
        let static_count = pictures.len() as u32;
        let texture = sprite_array(
            device,
            size,
            static_count.saturating_add(DYNAMIC_STANDEE_SLOTS),
        );
        self.layers.clear();
        for (layer, (id, rgba)) in pictures.iter().enumerate() {
            write_layer(queue, &texture, size, layer as u32, rgba);
            self.layers.insert(id.clone(), layer as u32);
        }
        self.bind_group = bind(device, &self.layout, &self.uniform, &texture, &self.sampler);
        self.sprite_texture = Some(texture);
        self.layer_px = size;
        self.static_layer_count = static_count;
        self.dynamic_layers_used = 0;
        self.dynamic_standees.clear();
        self.pending_standees.borrow_mut().clear();
        self.library = Some(manifest);
    }

    /// Uploads any decoded custom standee PNGs into reserved GPU texture-array layers and starts
    /// background fetches for any newly seen `CombatantVisual::standee_url` (`ALPHA-153`).
    pub fn ensure_standees(&mut self, queue: &wgpu::Queue, combatants: &[CombatantView]) {
        let Some(texture) = self.sprite_texture.as_ref() else {
            return;
        };
        let expected_bytes = (self.layer_px[0] as usize)
            .saturating_mul(self.layer_px[1] as usize)
            .saturating_mul(4);
        let ready: Vec<(String, Option<Vec<u8>>)> =
            std::mem::take(&mut *self.pending_standees.borrow_mut());
        for (url, decoded) in ready {
            match decoded {
                Some(rgba)
                    if rgba.len() == expected_bytes
                        && self.dynamic_layers_used < DYNAMIC_STANDEE_SLOTS =>
                {
                    let layer = self.static_layer_count + self.dynamic_layers_used;
                    self.dynamic_layers_used += 1;
                    write_layer(queue, texture, self.layer_px, layer, &rgba);
                    self.dynamic_standees
                        .insert(url, DynamicStandeeSlot::Ready { layer });
                }
                _ => {
                    self.dynamic_standees
                        .insert(url, DynamicStandeeSlot::Failed);
                }
            }
        }
        let [width, height] = self.layer_px;
        for combatant in combatants {
            let Some(url) = combatant
                .visual
                .as_ref()
                .and_then(|visual| visual.standee_url.as_deref())
                .filter(|url| url.starts_with('/'))
            else {
                continue;
            };
            if self.dynamic_standees.contains_key(url) {
                continue;
            }
            if self.dynamic_layers_used >= DYNAMIC_STANDEE_SLOTS {
                continue;
            }
            let owned_url = url.to_owned();
            self.dynamic_standees
                .insert(owned_url.clone(), DynamicStandeeSlot::Loading);
            let pending = Rc::clone(&self.pending_standees);
            spawn_local(async move {
                let mut fetched = None;
                for next_delay in [Some(300_u32), Some(900), None] {
                    match fetch::bytes(&owned_url).await {
                        Ok(bytes) => {
                            fetched = Some(bytes);
                            break;
                        }
                        Err(error)
                            if let Some(delay_ms) = next_delay
                                && error.is_transient()
                                && let Some(window) = web_sys::window() =>
                        {
                            crate::app::sleep_ms(&window, delay_ms).await;
                        }
                        Err(_) => break,
                    }
                }
                let rgba = match fetched {
                    Some(bytes) => decode_standee_rgba(&bytes, width, height).await.ok(),
                    None => None,
                };
                pending.borrow_mut().push((owned_url, rgba));
            });
        }
    }

    /// Whether combatant `id` has a sprite (custom standee or manifest art).
    pub fn has_art_for(
        &self,
        id: &str,
        kind: &str,
        size: CreatureSize,
        standee_url: Option<&str>,
        has_custom_visual: bool,
    ) -> bool {
        self.art_layer_for(id, kind, size, standee_url, has_custom_visual)
            .is_some()
    }

    /// The art id of combatant `id` of `kind` and `size` (`sprites::SpriteManifest::art_for`),
    /// once the library is loaded.
    pub fn art_id(&self, id: &str, kind: &str, size: CreatureSize) -> Option<&str> {
        self.library.as_ref()?.sprites.art_for(id, kind, size)
    }

    /// How figure `id`'s model looks this frame (as its sprite would), once `set_figures` has it.
    pub fn model_look(&self, id: &str) -> Option<ModelLook> {
        let figure = self.figures.iter().find(|figure| figure.id == id)?;
        let sprite = &figure.sprite;
        Some(ModelLook {
            tint: picture_tint(sprite.pose, false, sprite.side, &sprite.look),
            flash: sprite.flash,
            flash_colour: self.family_colour(sprite.flash_family).unwrap_or([1.0; 3]),
            fade: sprite.look.fade,
            grey: sprite.look.grey,
            rim: side_rim(sprite.side),
            shimmer: sprite.look.shimmer,
            body: figure.body,
        })
    }

    fn art_layer_for(
        &self,
        id: &str,
        kind: &str,
        size: CreatureSize,
        standee_url: Option<&str>,
        has_custom_visual: bool,
    ) -> Option<(u32, Facing, bool)> {
        if let Some(url) = standee_url
            && let Some(DynamicStandeeSlot::Ready { layer }) = self.dynamic_standees.get(url)
        {
            return Some((*layer, Facing::Front, false));
        }
        let sprites = &self.library.as_ref()?.sprites;
        let art_id = if has_custom_visual {
            sprites.art_for_fallback(kind, size)?
        } else {
            sprites.art_for(id, kind, size)?
        };
        let layer = *self.layers.get(art_id)?;
        let art = sprites.art.get(art_id)?;
        Some((layer, art.faces, art.silhouette))
    }

    /// Plays `line`'s cue on `grid`, its creatures where `place_of` says they stood and when they
    /// were ready; a feature as the attack of kind `delivery` that delivers it shows it
    /// (`VfxManifest::delivered`). Nothing without a cue or before the library is loaded.
    pub fn stage(
        &mut self,
        line: &FeedLine,
        grid: &GridView,
        place_of: &dyn Fn(&str) -> Option<(Place, f64)>,
        delivery: Option<(u64, CueKind)>,
        now_ms: f64,
        touched: &[&str],
    ) {
        let (Some(manifest), Some(cue)) = (&self.library, &line.cue) else {
            return;
        };
        let look = manifest.look(cue, line.area.as_ref().map(|area| area.shape.as_str()));
        let accent = delivery.filter(|(_, kind)| {
            matches!(kind, CueKind::Melee | CueKind::Ranged)
                && cue.feature.is_some()
                && cue.kind == CueKind::Target
                && line.shots.is_empty()
                && line.target.is_some()
                && look.form.is_strike()
        });
        let look = match delivery {
            Some((_, by)) if cue.feature.is_some() => manifest.delivered(look, by),
            _ => look,
        };
        let family = self.families.get(&look.family).copied().unwrap_or(0);
        let rider = look
            .rider
            .as_ref()
            .and_then(|rider| self.families.get(rider).copied());
        let actor = line
            .actor
            .as_deref()
            .and_then(|id| Some((id.to_owned(), place_of(id)?)));
        let ready_ms = actor.as_ref().map_or(now_ms, |(_, (_, ready))| *ready);
        let mut aims: Vec<Aim> = line
            .shots
            .iter()
            .filter_map(|shot| {
                Some(Aim {
                    id: shot.target.clone(),
                    place: place_of(&shot.target)?.0,
                    hit: shot.hit,
                    critical: shot.critical,
                })
            })
            .collect();
        if aims.is_empty() {
            for &id in touched {
                if let Some((place, _)) = place_of(id) {
                    aims.push(Aim {
                        id: id.into(),
                        place,
                        hit: Some(true),
                        critical: false,
                    });
                }
            }
        }
        // A feature draws no line of fire: it is aimed at its line's target.
        if aims.is_empty()
            && cue.feature.is_some()
            && let Some(target) = &line.target
            && let Some((place, _)) = place_of(target)
        {
            aims.push(Aim {
                id: target.clone(),
                place,
                hit: None,
                critical: false,
            });
        }
        let floor =
            |square: Option<[u16; 2]>| square.map(|[col, row]| grid.square_centre_m(col, row));
        let area = matches!(cue.kind, CueKind::Area | CueKind::Zone)
            .then(|| line.area.as_ref().map(|area| StagedArea::on(grid, area)))
            .flatten();
        let staged = Staged {
            seq: line.seq,
            look,
            family,
            actor: actor.map(|(id, (place, _))| (id, place)),
            aims,
            area,
            from: floor(cue.from),
            to: floor(cue.to),
            ready_ms,
            rider,
        };
        if let Some((attack, _)) = accent {
            self.play.accent(attack, staged);
        } else {
            self.play.add(&staged);
        }
    }

    /// Forgets every effect (a restarted battle).
    pub fn clear(&mut self) {
        self.play.clear();
        self.footsteps.clear();
    }

    pub fn charge_release(&self, actor: &str, now_ms: f64) -> Option<f64> {
        self.play.charge_release(actor, now_ms)
    }

    pub fn pose_casts(&mut self, now_ms: f64, anchors: impl Fn(&str) -> Option<[[f32; 3]; 2]>) {
        self.play.pose_casts(now_ms, anchors);
    }

    pub fn pose_blow(&mut self, seq: u64, now_ms: f64, point: Option<[f32; 3]>) {
        self.play.pose_blow(seq, now_ms, point);
    }

    pub fn place_melee_contact(
        &mut self,
        seq: u64,
        now_ms: f64,
        tip: [f32; 3],
        chest: Option<[f32; 3]>,
    ) {
        self.play.place_melee_contact(seq, now_ms, tip, chest);
    }

    pub fn follow_contact(
        &mut self,
        now_ms: f64,
        chest: impl Fn(&str) -> Option<([f32; 3], df_rig::Quat)>,
    ) {
        self.play.follow_contact(now_ms, chest);
    }

    pub fn clear_ally(&mut self, seq: u64) {
        self.play.clear_ally(seq);
    }

    /// What landed in the cues staged since the last call (`vfx_play::Landing`).
    pub fn take_landings(&mut self) -> Vec<Landing> {
        self.play.take_landings()
    }

    /// What `take_landings` would take, left in place (the sound cues read it first).
    pub fn landings(&self) -> &[Landing] {
        self.play.landings()
    }

    pub fn missile_at(&self, seq: u64, now_ms: f64) -> Option<[f32; 3]> {
        self.play.missile_at(seq, now_ms)
    }

    pub fn launch_ms(&self, seq: u64) -> Option<f64> {
        self.play.launch_ms(seq)
    }

    /// The effect parts started and ended since the log was last sent, oldest first (the sound
    /// cues read the ones a frame adds).
    pub fn logged(&self) -> &[VfxLogEntry] {
        &self.log.entries
    }

    /// Whether hits in `family` rumble (thunder and force).
    pub fn rumbles(&self, family: u32) -> bool {
        let Some(manifest) = &self.library else {
            return false;
        };
        manifest
            .family_order()
            .get(family as usize)
            .and_then(|id| manifest.families.get(*id))
            .is_some_and(|family| matches!(family.shader, Shader::Thunder | Shader::Force))
    }

    /// The battle `grid`'s floor, where the walkers' footfalls kick up dust.
    pub fn set_floor(&mut self, grid: &GridView) {
        self.footsteps.set_grid(grid);
    }

    /// How strongly the walkers kick up dust (the scene's `footsteps.strength`), 0 to 1.
    pub fn set_footsteps(&mut self, strength: f32) {
        self.footsteps.set_strength(strength);
    }

    /// The battle `grid`'s area, for the dust.
    pub fn set_battle(&mut self, grid: &GridView) {
        let floor = grid.origin_m[1];
        self.area = Some((
            [grid.origin_m[0], floor, grid.origin_m[2]],
            [
                grid.origin_m[0] + f32::from(grid.cols) * grid.square_m,
                floor + DUST_HEIGHT_M,
                grid.origin_m[2] + f32::from(grid.rows) * grid.square_m,
            ],
        ));
    }

    /// Adds `entries` timed on `clock` (the figures' animation, `anim:` recipes, the captions,
    /// the pause and the frame timings) to the effect log, on the page's clock.
    pub fn record(&mut self, entries: Vec<VfxLogEntry>, clock: LogClock) {
        let entries = self.on_page_clock(entries, clock);
        self.log.entries.extend(entries);
    }

    /// Adds the camera feel's timings, timed on `clock`, to the effect log as `feel:<kick>`
    /// recipes.
    pub fn record_feel(&mut self, events: Vec<FeelEvent>, clock: LogClock) {
        let entries = events
            .into_iter()
            .map(|event| VfxLogEntry {
                seq: 0,
                recipe: format!("feel:{}", event.kick),
                part: event.part.to_owned(),
                phase: if event.start {
                    VfxPhase::Start
                } else {
                    VfxPhase::End
                },
                at_ms: event.at_ms,
                duration_ms: event.duration_ms,
                hit: None,
                play_ms: None,
            })
            .collect();
        self.record(entries, clock);
    }

    /// Family `index`'s hottest colour (linear RGB), once the library is loaded.
    pub fn family_colour(&self, index: u32) -> Option<[f32; 3]> {
        let manifest = self.library.as_ref()?;
        let id = manifest.family_order().get(index as usize).copied()?;
        Some(manifest.families.get(id)?.core)
    }

    /// The index of family `id`, else the first family.
    pub(crate) fn family(&self, id: &str) -> u32 {
        self.families.get(id).copied().unwrap_or(0)
    }

    /// Runs the standing pictures' bob `breath_ms` ahead of the stage's clock: while the battle
    /// is paused its clock stands still and they keep breathing (`pause::PauseClock::breath_ms`).
    pub fn set_breath(&mut self, breath_ms: f64) {
        self.breath_ms = breath_ms;
    }

    pub fn plant(
        &mut self,
        figure: &FigureState<'_>,
        step: crate::battle_stride::Plant,
        now_ms: f64,
    ) {
        let walker = Walker {
            id: figure.id,
            base: step.at,
            measured_since: figure.travel.map(|t| t.started_ms),
            size: figure.size,
            pose: figure.pose,
        };
        self.footsteps
            .plant(&walker, figure.heading, step.running, now_ms);
    }

    /// The figures to stand pictures for this frame (those with art), with their conditions.
    pub fn set_figures(&mut self, figures: &[FigureState<'_>], now_ms: f64) {
        let walkers: Vec<Walker<'_>> = figures
            .iter()
            .map(|figure| Walker {
                measured_since: figure.travel.map(|t| t.started_ms),
                id: figure.id,
                base: figure.base,
                size: figure.size,
                pose: figure.pose,
            })
            .collect();
        let stepped = self.footsteps.follow(&walkers, now_ms);
        if !stepped.is_empty() {
            self.record(stepped, LogClock::Stage);
        }
        let mut kept = Vec::with_capacity(figures.len());
        for figure in figures {
            let Some((layer, faces, silhouette)) = self
                .art_layer_for(
                    figure.id,
                    figure.kind,
                    figure.size,
                    figure.standee_url,
                    figure.has_custom_visual,
                )
                .or_else(|| figure.modelled.then_some((0, Facing::Front, false)))
            else {
                continue;
            };
            let statuses = self.statuses(figure);
            let body = self.body(figure);
            let look = statuses
                .iter()
                .map(|(status, _)| status.picture())
                .fold(PictureLook::PLAIN, PictureLook::with);
            kept.push(SpriteFigure {
                id: figure.id.to_owned(),
                quadruped: figure.modelled
                    && crate::battle_cast::wolf(figure.kind)
                    && !figure.has_custom_visual,
                modelled: figure.modelled,
                statuses,
                body,
                sprite: Sprite {
                    base: figure.base,
                    heading: figure.heading,
                    size: figure.size,
                    side: figure.side,
                    pose: figure.pose,
                    layer,
                    faces,
                    silhouette,
                    flash: self.play.flash(figure.id, now_ms),
                    flash_family: self.play.flash_family(figure.id, now_ms).unwrap_or(0),
                    look,
                    bob_ms: now_ms + self.breath_ms + bob_phase_ms(figure.id),
                },
            });
        }
        self.figures = kept;
    }

    /// The looks on `figure`, each once, in a fixed order, with the family the library gives
    /// its condition (a dying figure's heartbeat in `DYING_FAMILY`); none on the dead.
    fn statuses(&self, figure: &FigureState<'_>) -> Vec<(Status, u32)> {
        if figure.conditions.is_empty() && figure.pose != Pose::Down {
            return Vec::new();
        }
        let Some(manifest) = self.library.as_ref().filter(|_| figure.pose != Pose::Dead) else {
            return Vec::new();
        };
        let mut looks: BTreeMap<Status, u32> = BTreeMap::new();
        for condition in figure.conditions {
            if let Some(status) = Status::of_condition(condition) {
                if figure.close
                    && !matches!(
                        status,
                        Status::Burning | Status::Raging | Status::Poisoned | Status::Frightened
                    )
                {
                    continue;
                }
                let family = manifest
                    .conditions
                    .get(condition)
                    .map_or(STATUS_FAMILY, String::as_str);
                looks.entry(status).or_insert_with(|| self.family(family));
            }
        }
        // A burning combatant already has a full flame volume and embers.
        if looks.contains_key(&Status::Burning) {
            looks.remove(&Status::Raging);
        }
        if figure.pose == Pose::Down && !figure.close {
            looks.remove(&Status::Asleep);
            looks.insert(Status::Dying, self.family(DYING_FAMILY));
        }
        looks.into_iter().collect()
    }

    /// The looks `figure` wears on its body (`status::body_slots`), in its conditions' family
    /// colours; none on the dead.
    fn body(&self, figure: &FigureState<'_>) -> [[f32; 4]; BodyLook::COUNT] {
        let Some(manifest) = self.library.as_ref().filter(|_| figure.pose != Pose::Dead) else {
            return [[0.0; 4]; BodyLook::COUNT];
        };
        body_slots(figure.conditions, &manifest.body_looks, |condition| {
            let family = manifest
                .conditions
                .get(condition)
                .map_or(STATUS_FAMILY, String::as_str);
            self.family_colour(self.family(family)).unwrap_or([1.0; 3])
        })
    }

    /// Records live swinging blade samples (all held blades — one-handed, two-handed, daggers,
    /// main-hand and off-hand) so `VfxPlay` emits `Mask::Swing` (`swing_mask`) crescent trails.
    pub fn set_blade_swings(
        &mut self,
        swings: &BTreeMap<(String, WeaponSlotKind), BladeSwingSample>,
    ) {
        let steel = self.family("steel");
        for ((id, _), sample) in swings {
            self.play.record_blade_swing(id, *sample, steel);
        }
    }

    /// Blade exposure is handled by BattleScene once, after camera blur.
    pub fn set_bowstrings(
        &mut self,
        bowstrings: &BTreeMap<String, BowstringDraw>,
        slings: &[crate::figures::Vertex],
    ) {
        self.slings.clear();
        self.slings.extend_from_slice(slings);
        self.bowstrings.clear();
        self.bowstrings.extend(bowstrings.values().copied());
        for string in self.bowstrings.iter().filter(|s| s.is_drawing) {
            self.play.align_arrow(string.seq, string.arrow_origin());
        }
    }

    /// Draws the sprites, missiles and effects at `now_ms`, seen through the camera `set_camera`
    /// gave this frame, into `targets`.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DrawTargets<'_>,
        now_ms: f64,
    ) -> crate::atmosphere::spill::Lights {
        let before_ms = self.last_frame_ms.unwrap_or(now_ms);
        self.last_frame_ms = Some(now_ms);
        let mut frame = self
            .play
            .build_exposed(now_ms, before_ms, self.exposure_share);
        if let Some(shot) = self.shot {
            shot.emit_exposed(
                &mut frame,
                self.family(if shot.model.is_some() {
                    "steel"
                } else {
                    "arcane"
                }),
                self.exposure_share,
            );
        }
        let played = self.play.take_log();
        if !played.is_empty() {
            let played = self.on_page_clock(played, LogClock::Stage);
            self.log.entries.extend(played);
        }
        self.fill_sprite_vertices(self.eye);
        let mut quads = frame.quads;
        if let Some(aura) = self.preview {
            aura.emit(&mut quads, ((now_ms / 1000.0) % 3600.0) as f32);
        }
        if let Some(cast) = self.cast {
            let shutter = (now_ms - before_ms) as f32 * self.exposure_share * 0.001;
            cast.emit_exposed(&mut quads, ((now_ms / 1000.0) % 3600.0) as f32, shutter);
        }
        self.dress_figures(&mut quads, now_ms);
        let lights = crate::atmosphere::spill::Lights::collect(&quads, &self.tints);
        // A taut cord needs a continuous edge, including where the nock
        // meets the draw hand. The glow of a beam fades at both ends.
        let start = frame.missiles.len();
        for string in &self.bowstrings {
            crate::projectiles::add_string(
                &mut frame.missiles,
                string.top,
                string.nock,
                string.bottom,
            );
        }
        frame
            .missiles_before
            .extend(frame.missiles[start..].iter().map(|v| [v[0], v[1], v[2]]));
        frame.missiles.extend_from_slice(&self.slings);
        frame
            .missiles_before
            .extend(self.slings.iter().map(|v| [v[0], v[1], v[2]]));
        // The same lit mesh shown in flight sits on the string up to the release frame.
        for string in self.bowstrings.iter().filter(|s| s.is_drawing) {
            let model = crate::vfx::Model::Arrow;
            let origin = string.arrow_origin();
            let start = frame.missiles.len();
            crate::projectiles::add_missile(
                &mut frame.missiles,
                model,
                origin,
                string.arrow_direction,
                0.,
            );
            frame
                .missiles_before
                .extend(frame.missiles[start..].iter().map(|v| [v[0], v[1], v[2]]));
        }
        self.dust(&mut quads, now_ms);
        self.footsteps
            .draw(&mut quads, self.family(FOOTSTEP_FAMILY), now_ms);
        if self.sprite_now.is_empty() && frame.missiles.is_empty() && quads.is_empty() {
            return lights;
        }
        self.sprite_buf
            .upload(device, queue, &self.sprite_now, &mut self.upload_bytes);
        self.sprite_before_buf
            .upload(device, queue, &self.sprite_before, &mut self.upload_bytes);
        self.missile_buf
            .upload(device, queue, &frame.missiles, &mut self.upload_bytes);
        self.missile_before_buf.upload(
            device,
            queue,
            &frame.missiles_before,
            &mut self.upload_bytes,
        );
        self.piece_buf
            .upload(device, queue, &quads, &mut self.upload_bytes);
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        if !self.sprite_now.is_empty() || !frame.missiles.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield vfx"),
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
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            for (pipeline, now_buf, before_buf) in [
                (&self.sprites, &self.sprite_buf, &self.sprite_before_buf),
                (&self.solids, &self.missile_buf, &self.missile_before_buf),
            ] {
                if let (Some((now_slice, count)), Some((before_slice, _))) =
                    (now_buf.slice(), before_buf.slice())
                {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, now_slice);
                    pass.set_vertex_buffer(1, before_slice);
                    pass.draw(0..count, 0..1);
                }
            }
        }
        if let Some((slice, count)) = self.piece_buf.slice() {
            // Resolve after every depth writer. A fragment can see the near
            // side of a volume even if its centre is behind a character.
            if self
                .scene_depth
                .as_ref()
                .is_none_or(|(view, _)| view != targets.depth)
            {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("battlefield vfx depth"),
                    layout: &self.depth_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(targets.depth),
                    }],
                });
                self.scene_depth = Some((targets.depth.clone(), group));
            }
            let Some((_, depth)) = &self.scene_depth else {
                return lights;
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield volumes"),
                color_attachments: &[attachment(targets.colour)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pieces);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, depth, &[]);
            pass.set_vertex_buffer(0, slice);
            pass.draw(0..count, 0..1);
        }
        lights
    }

    /// Each sprite seen from `eye`, and each of its vertices where it stood on the last frame,
    /// written into `self.sprite_now` and `self.sprite_before`.
    fn fill_sprite_vertices(&mut self, eye: [f32; 3]) {
        let aspect = self
            .library
            .as_ref()
            .map_or(1.0, |manifest| manifest.sprites.aspect());
        self.sprite_now.clear();
        self.sprite_before.clear();
        let mut old_stood = std::mem::take(&mut self.stood);
        for figure in self.figures.iter().filter(|figure| !figure.modelled) {
            add_sprite(&mut self.sprite_now, &figure.sprite, eye, aspect);
            let here = Stood {
                base: figure.sprite.base,
                heading: figure.sprite.heading,
                eye,
                bob_ms: figure.sprite.bob_ms,
            };
            let (key, then) = match old_stood.remove_entry(&figure.id) {
                Some((key, then)) => (key, then),
                None => (figure.id.clone(), here),
            };
            self.sprite_prev.clear();
            let sprite_then = Sprite {
                base: then.base,
                heading: then.heading,
                bob_ms: then.bob_ms,
                ..figure.sprite
            };
            add_sprite(&mut self.sprite_prev, &sprite_then, then.eye, aspect);
            self.sprite_before.extend(
                self.sprite_prev
                    .iter()
                    .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
            );
            self.stood.insert(key, here);
        }
    }

    /// The table base is a square centre. During an attack the animation
    /// advances independently, taking the shadow and aura with it.
    pub fn follow_poses(&mut self, models: &crate::model_stage::ModelStage) {
        for figure in &mut self.figures {
            if figure.modelled
                && figure.sprite.pose == Pose::Standing
                && let Some(ground) = models.effect_ground(&figure.id)
            {
                figure.sprite.base = ground;
            }
        }
    }

    /// Each figure's contact shadow and every figure's looks.
    fn dress_figures(&self, quads: &mut Vec<VfxVertex>, now_ms: f64) {
        for figure in &self.figures {
            let sprite = &figure.sprite;
            let bearer = Bearer {
                base: sprite.base,
                height_m: crate::figures::height_m(sprite.size)
                    * if figure.quadruped { 0.54 } else { 1. },
                radius_m: f32::from(sprite.size.squares()) * BASE_RADIUS_M,
                standing: sprite.pose == Pose::Standing,
            };
            add_shadow(quads, 0, &bearer);
            for (index, (status, family)) in figure.statuses.iter().enumerate() {
                add_status(quads, *status, *family, &bearer, index);
                if matches!(status, Status::Burning | Status::Raging) {
                    crate::status::add_embers(quads, *family, &bearer, &figure.id, now_ms);
                }
            }
        }
    }

    /// Dust motes drifting slowly over the battle area, each on its own loop, at `now_ms`.
    fn dust(&self, quads: &mut Vec<VfxVertex>, now_ms: f64) {
        let Some((low, high)) = self.area else {
            return;
        };
        let family = self.family(DUST_FAMILY);
        let seconds = (now_ms / 1000.0 % 3600.0) as f32;
        for mote in 0..DUST_MOTES {
            let seed = |salt: u32| {
                let hashed = (mote.wrapping_mul(2_654_435_761) ^ salt.wrapping_mul(40_503))
                    .wrapping_mul(2_246_822_519);
                (hashed >> 8) as f32 / (1 << 24) as f32
            };
            let span = |axis: usize, share: f32| low[axis] + (high[axis] - low[axis]) * share;
            let drift = seconds * DUST_DRIFT_MPS;
            let wrap = |start: f32, axis: usize| {
                let size = (high[axis] - low[axis]).max(0.1);
                let travelled = (start - low[axis] + drift * (0.4 + seed(7 + axis as u32))) % size;
                low[axis] + travelled
            };
            let at = [
                wrap(span(0, seed(1)), 0),
                span(1, 0.1 + 0.9 * seed(2)) + (seconds * 0.4 + seed(3) * 6.0).sin() * 0.15,
                wrap(span(2, seed(4)), 2),
            ];
            let paint = Paint {
                family,
                mask: Mask::Dust,
                life: 0.5,
                seed: seed(5),
                strength: 0.18 + 0.22 * seed(6),
            };
            billboard(quads, at, DUST_SIZE_M * (0.6 + seed(8)), &paint);
        }
    }

    /// Sets this frame's `camera` at `now_ms` (`previous`, the last frame's view-projection, for
    /// the velocity), before `draw`.
    pub fn set_camera(
        &mut self,
        queue: &wgpu::Queue,
        camera: &CameraFrame,
        previous: &Mat4,
        now_ms: f64,
    ) {
        self.eye = camera.eye;
        self.play.eye = camera.eye;
        // The shaders' clock wraps hourly, so its seconds keep their precision.
        let eye = [
            camera.eye[0],
            camera.eye[1],
            camera.eye[2],
            ((now_ms / 1000.0) % 3600.0) as f32,
        ];
        let size = [
            camera.width as f32,
            camera.height as f32,
            camera.near,
            camera.far,
        ];
        let view_projection = camera.view_projection();
        let mut bytes = [0_u8; STAGE_BYTES as usize];
        for (index, value) in view_projection
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .enumerate()
        {
            let at = index * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[160..160 + self.family_table.len()].copy_from_slice(&self.family_table);
        queue.write_buffer(&self.uniform, 0, &bytes);
    }

    /// Sends the effects started and ended since the last report to the host, at most every
    /// `LOG_EVERY_MS`; a report the host does not take is dropped, not retried.
    pub fn flush_log(&mut self, now_ms: f64) {
        if self.log.entries.is_empty() || now_ms - self.log_sent_ms < LOG_EVERY_MS {
            return;
        }
        self.log_sent_ms = now_ms;
        let report = std::mem::take(&mut self.log);
        let Ok(body) = serde_json::to_string(&report) else {
            return;
        };
        let address = vfx_log_address(&self.level);
        spawn_local(async move {
            // The fight goes on without its effect log; the host records what reaches it.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}

/// Decodes PNG or WebP standee bytes into straight RGBA8 pixels sized `width x height` via the
/// browser's `ImageBitmap` + `OffscreenCanvas` pipeline.
async fn decode_standee_rgba(bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let window = web_sys::window().ok_or_else(|| "no window".to_owned())?;
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array.into());
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)
        .map_err(|_| "standee blob failed".to_owned())?;
    let bitmap_promise = window
        .create_image_bitmap_with_blob(&blob)
        .map_err(|_| "createImageBitmap failed".to_owned())?;
    let bitmap_js = JsFuture::from(bitmap_promise)
        .await
        .map_err(|_| "standee decode failed".to_owned())?;
    let bitmap: web_sys::ImageBitmap = bitmap_js
        .dyn_into()
        .map_err(|_| "standee bitmap cast failed".to_owned())?;
    let canvas = web_sys::OffscreenCanvas::new(width, height)
        .map_err(|_| "OffscreenCanvas failed".to_owned())?;
    let ctx_js = canvas
        .get_context("2d")
        .map_err(|_| "OffscreenCanvas 2d failed".to_owned())?
        .ok_or_else(|| "no 2d context".to_owned())?;
    let ctx: web_sys::OffscreenCanvasRenderingContext2d = ctx_js
        .dyn_into()
        .map_err(|_| "2d context cast failed".to_owned())?;
    ctx.clear_rect(0.0, 0.0, f64::from(width), f64::from(height));
    let draw_ok = ctx
        .draw_image_with_image_bitmap_and_dw_and_dh(
            &bitmap,
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        )
        .is_ok();
    bitmap.close();
    if !draw_ok {
        return Err("drawImage failed".to_owned());
    }
    let data = ctx
        .get_image_data(0.0, 0.0, f64::from(width), f64::from(height))
        .map_err(|_| "getImageData failed".to_owned())?;
    Ok(data.data().0)
}

/// Each figure bobs on its own phase, from its id.
fn bob_phase_ms(id: &str) -> f64 {
    let hash = id.bytes().fold(2_166_136_261_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    });
    f64::from(hash % 2400)
}

struct Pipelines<'a> {
    device: &'a wgpu::Device,
    shader: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
}

impl Pipelines<'_> {
    fn pipeline(
        &self,
        label: &str,
        entries: (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        targets: &[Option<wgpu::ColorTargetState>],
        depth_write: bool,
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(self.layout),
                vertex: wgpu::VertexState {
                    module: self.shader,
                    entry_point: Some(entries.0),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: self.shader,
                    entry_point: Some(entries.1),
                    compilation_options: Default::default(),
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth_write.then_some(wgpu::DepthStencilState {
                    format: countersplat_render::DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    /// Opaque targets: the colour replaced and the velocity written.
    fn moving_targets() -> [Option<wgpu::ColorTargetState>; 2] {
        [
            Some(wgpu::ColorTargetState {
                format: SCENE_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: VELOCITY_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ]
    }

    fn pieces(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2, 4 => Float32x4,
            5 => Float32
        ];
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VfxVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(premultiplied),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        self.pipeline(
            "battlefield effects",
            ("vs_piece", "fs_piece"),
            &buffers,
            &targets,
            false,
        )
    }

    fn solids(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let previous = wgpu::vertex_attr_array![2 => Float32x3];
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &previous,
            }),
        ];
        let mut targets = Self::moving_targets();
        if let Some(colour) = &mut targets[0] {
            colour.blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        }
        self.pipeline(
            "battlefield missiles",
            ("vs_solid", "fs_solid"),
            &buffers,
            &targets,
            true,
        )
    }

    fn sprites(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32, 3 => Float32x4, 5 => Float32x4
        ];
        let previous = wgpu::vertex_attr_array![4 => Float32x3];
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<SpriteVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &previous,
            }),
        ];
        self.pipeline(
            "battlefield sprites",
            ("vs_sprite", "fs_sprite"),
            &buffers,
            &Self::moving_targets(),
            true,
        )
    }
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    pictures: &wgpu::Texture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let view = pictures.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("battlefield vfx bindings"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// How many mip levels a picture `size` gets, down to about 16 pixels on its shorter side.
pub(crate) fn mip_levels(size: [u32; 2]) -> u32 {
    (size[0].min(size[1]) / 16).max(1).ilog2() + 1
}

/// A sprite array of `layers` pictures `size` in pixels.
pub(crate) fn sprite_array(device: &wgpu::Device, size: [u32; 2], layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("battlefield sprite pictures"),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: mip_levels(size),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Writes picture `rgba` and its smaller mips to `layer` of `texture`.
pub(crate) fn write_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: [u32; 2],
    layer: u32,
    rgba: &[u8],
) {
    let mut level_size = size;
    let mut pixels = rgba.to_vec();
    for level in 0..mip_levels(size) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(level_size[0] * 4),
                rows_per_image: Some(level_size[1]),
            },
            wgpu::Extent3d {
                width: level_size[0],
                height: level_size[1],
                depth_or_array_layers: 1,
            },
        );
        (pixels, level_size) = halve(&pixels, level_size);
    }
}

/// A picture at half the size, each pixel the alpha-weighted mean of four, so transparent edges
/// do not darken it.
fn halve(rgba: &[u8], size: [u32; 2]) -> (Vec<u8>, [u32; 2]) {
    let half = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
    let mut out = vec![0_u8; (half[0] * half[1] * 4) as usize];
    for y in 0..half[1] {
        for x in 0..half[0] {
            let mut sum = [0_u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(size[0] - 1), (y * 2 + dy).min(size[1] - 1));
                let at = ((sy * size[0] + sx) * 4) as usize;
                let alpha = u32::from(rgba[at + 3]);
                for channel in 0..3 {
                    sum[channel] += u32::from(rgba[at + channel]) * alpha;
                }
                sum[3] += alpha;
            }
            let at = ((y * half[0] + x) * 4) as usize;
            for channel in 0..3 {
                out[at + channel] = (sum[channel] / sum[3].max(1)) as u8;
            }
            out[at + 3] = (sum[3] / 4) as u8;
        }
    }
    (out, half)
}
