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

mod cues;
mod figures;
mod gpu;
mod library;
mod render;

pub use cues::LogClock;
pub use figures::{FigureState, ModelLook};
pub(crate) use gpu::{mip_levels, sprite_array, write_layer};
pub use library::load_library;
pub use render::DrawTargets;

use self::figures::{SpriteFigure, Stood};
use self::gpu::DynamicVertexBuffer;
use self::library::{DynamicStandeeSlot, PendingStandee};
use crate::footsteps::Footsteps;
use crate::sprites::SpriteVertex;
use crate::vfx::VfxManifest;
use crate::vfx_play::{ShotPreview, VfxPlay};
use crate::vfx_shapes::{SpellAura, SpellCast};
use crate::weapons::BowstringDraw;
use crate::wire::VfxLogReport;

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
