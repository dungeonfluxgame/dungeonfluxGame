//! The effects, missiles and figure sprites on the GPU. It loads the effect library (the manifest
//! and its sprites, through `wire::path::VFX_FILE`), turns the host's cues into playing effects
//! (`vfx_play`), stands each combatant's picture on its base (`sprites`), and draws them all in one
//! pass after the figures' bases and before the motion blur: sprites and missiles write depth and
//! their own motion to the velocity picture, effects blend over them (premultiplied) and leave
//! the velocity as it is, so the blur smears only what moves. It reports each effect's start and
//! end to the host, which records them as `BATTLE vfx` lines.
use std::collections::BTreeMap;

use countersplat_render::camera::Mat4;
use wasm_bindgen_futures::spawn_local;
use wgpu::util::DeviceExt;

use crate::camera::CameraFrame;
use crate::feel::FeelEvent;
use crate::fetch;
use crate::figures::{Pose, Vertex};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::sprites::{Sprite, SpriteArt, SpriteVertex, add_sprite};
use crate::status::{Bearer, PictureLook, Status, add_beacon, add_shadow, add_status};
use crate::vfx::{MAX_FAMILIES, Shader, VfxManifest};
use crate::vfx_play::{Aim, Landing, Place, Staged, StagedArea, VfxPlay};
use crate::vfx_shapes::{Mask, Paint, VfxVertex, billboard};
use crate::wire::{
    CreatureSize, CueKind, FeedLine, GridView, Side, VFX_MANIFEST_FILE, VfxLogEntry, VfxLogReport,
    VfxPhase, vfx_file_address, vfx_log_address,
};

const SHADER: &str = include_str!("vfx.wgsl");
/// The stage uniform: two matrices, the eye and clock, the view's size and the family table.
const STAGE_BYTES: u64 = 160 + MAX_FAMILIES as u64 * 32;
/// The most sprite pictures the array holds.
const MOST_SPRITES: usize = 64;
/// The effects' log is sent at most this often, in milliseconds.
const LOG_EVERY_MS: f64 = 1000.0;
/// A figure's base radius for each square of the creature's space, in metres.
const BASE_RADIUS_M: f32 = 0.62;
/// The families (by id in the effect library) of the active combatant's beacon for each side, of
/// a dying figure's heartbeat and of the floating dust; a family the library lacks falls back to
/// its first.
const HERO_BEACON_FAMILY: &str = "hero";
const ENEMY_BEACON_FAMILY: &str = "blood";
const DYING_FAMILY: &str = "blood";
const DUST_FAMILY: &str = "gold";
/// The look of a condition the library's `conditions` table gives no family.
const STATUS_FAMILY: &str = "arcane";
/// How many dust motes drift over the battle area, how high they float and how big they are.
const DUST_MOTES: u32 = 36;
const DUST_HEIGHT_M: f32 = 3.0;
const DUST_SIZE_M: f32 = 0.035;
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
    sprite: Sprite,
    /// Its looks, each with its family's index.
    statuses: Vec<(Status, u32)>,
    active: bool,
}

pub struct VfxStage {
    pieces: wgpu::RenderPipeline,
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
    /// Each art id's layer in the sprite array.
    layers: BTreeMap<String, u32>,
    play: VfxPlay,
    figures: Vec<SpriteFigure>,
    stood: BTreeMap<String, Stood>,
    last_frame_ms: Option<f64>,
    /// The camera's eye on this frame, from `set_camera`.
    eye: [f32; 3],
    /// The combatant whose turn it is.
    active: Option<String>,
    /// The battle area's level bounds (low, high), for the dust.
    area: Option<([f32; 3], [f32; 3])>,
    level: String,
    log: VfxLogReport,
    log_sent_ms: f64,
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
        Self {
            pieces: pipelines.pieces(),
            solids: pipelines.solids(),
            sprites: pipelines.sprites(),
            layout,
            bind_group,
            uniform,
            sampler,
            library: None,
            families: BTreeMap::new(),
            family_table: vec![0; MAX_FAMILIES * 32],
            layers: BTreeMap::new(),
            play: VfxPlay::default(),
            figures: Vec::new(),
            stood: BTreeMap::new(),
            last_frame_ms: None,
            eye: [0.0; 3],
            active: None,
            area: None,
            level: level.to_owned(),
            log: VfxLogReport::default(),
            log_sent_ms: 0.0,
        }
    }

    /// Takes the loaded effect library: its family table and its sprites, in one array.
    pub fn set_library(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, library: Library) {
        let manifest = library.manifest;
        self.families.clear();
        let mut table = vec![0_u8; MAX_FAMILIES * 32];
        for (index, id) in manifest.family_order().into_iter().enumerate() {
            let family = &manifest.families[id];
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
        let size = manifest.sprites.layer_px;
        let texture = sprite_array(device, size, library.pictures.len() as u32);
        self.layers.clear();
        for (layer, (id, rgba)) in library.pictures.iter().enumerate() {
            write_layer(queue, &texture, size, layer as u32, rgba);
            self.layers.insert(id.clone(), layer as u32);
        }
        self.bind_group = bind(device, &self.layout, &self.uniform, &texture, &self.sampler);
        self.library = Some(manifest);
    }

    /// Whether combatant `id` of `kind` and `size` is drawn as a picture (and its stand-in body
    /// is not).
    pub fn has_art(&self, id: &str, kind: &str, size: CreatureSize) -> bool {
        self.art_layer(id, kind, size).is_some()
    }

    fn art_layer(&self, id: &str, kind: &str, size: CreatureSize) -> Option<(u32, &SpriteArt)> {
        let sprites = &self.library.as_ref()?.sprites;
        let art = sprites.art_for(id, kind, size)?;
        Some((*self.layers.get(art)?, sprites.art.get(art)?))
    }

    /// Plays `line`'s cue on `grid`, its creatures where `place_of` says they stood and when they
    /// were ready; nothing without a cue or before the library is loaded.
    pub fn stage(
        &mut self,
        line: &FeedLine,
        grid: &GridView,
        place_of: &dyn Fn(&str) -> Option<(Place, f64)>,
        now_ms: f64,
    ) {
        let (Some(manifest), Some(cue)) = (&self.library, &line.cue) else {
            return;
        };
        let look = manifest.look(cue, line.area.as_ref().map(|area| area.shape.as_str()));
        let family = self.families.get(&look.family).copied().unwrap_or(0);
        let actor = line
            .actor
            .as_deref()
            .and_then(|id| Some((id.to_owned(), place_of(id)?)));
        let ready_ms = actor.as_ref().map_or(now_ms, |(_, (_, ready))| *ready);
        let aims = line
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
        let floor =
            |square: Option<[u16; 2]>| square.map(|[col, row]| grid.square_centre_m(col, row));
        let area = matches!(cue.kind, CueKind::Area | CueKind::Zone)
            .then(|| line.area.as_ref().map(|area| StagedArea::on(grid, area)))
            .flatten();
        self.play.add(&Staged {
            seq: line.seq,
            look,
            family,
            actor: actor.map(|(id, (place, _))| (id, place)),
            aims,
            area,
            from: floor(cue.from),
            to: floor(cue.to),
            ready_ms,
        });
    }

    /// Forgets every effect (a restarted battle).
    pub fn clear(&mut self) {
        self.play.clear();
    }

    /// What landed in the cues staged since the last call (`vfx_play::Landing`).
    pub fn take_landings(&mut self) -> Vec<Landing> {
        self.play.take_landings()
    }

    /// What `take_landings` would take, left in place (the sound cues read it first).
    pub fn landings(&self) -> &[Landing] {
        self.play.landings()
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

    /// Whose turn it is, for the beacon, and the battle `grid`'s area, for the dust.
    pub fn set_battle(&mut self, active: Option<&str>, grid: &GridView) {
        self.active = active.map(str::to_owned);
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

    /// Adds the camera feel's timings to the effect log, as `feel:<kick>` recipes.
    pub fn record_feel(&mut self, events: Vec<FeelEvent>) {
        self.log
            .entries
            .extend(events.into_iter().map(|event| VfxLogEntry {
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
            }));
    }

    /// Family `index`'s hottest colour (linear RGB), once the library is loaded.
    pub fn family_colour(&self, index: u32) -> Option<[f32; 3]> {
        let manifest = self.library.as_ref()?;
        let id = manifest.family_order().get(index as usize).copied()?;
        Some(manifest.families.get(id)?.core)
    }

    /// The index of family `id`, else the first family.
    fn family(&self, id: &str) -> u32 {
        self.families.get(id).copied().unwrap_or(0)
    }

    /// The figures to stand pictures for this frame (those with art), with their conditions.
    pub fn set_figures(&mut self, figures: &[FigureState<'_>], now_ms: f64) {
        let mut kept = Vec::with_capacity(figures.len());
        for figure in figures {
            let Some((layer, art)) = self.art_layer(figure.id, figure.kind, figure.size) else {
                continue;
            };
            let statuses = self.statuses(figure);
            let look = statuses
                .iter()
                .map(|(status, _)| status.picture())
                .fold(PictureLook::PLAIN, PictureLook::with);
            kept.push(SpriteFigure {
                id: figure.id.to_owned(),
                active: self.active.as_deref() == Some(figure.id),
                statuses,
                sprite: Sprite {
                    base: figure.base,
                    heading: figure.heading,
                    size: figure.size,
                    side: figure.side,
                    pose: figure.pose,
                    layer,
                    faces: art.faces,
                    silhouette: art.silhouette,
                    flash: self.play.flash(figure.id, now_ms),
                    flash_family: self.play.flash_family(figure.id, now_ms).unwrap_or(0),
                    look,
                    bob_ms: now_ms + bob_phase_ms(figure.id),
                },
            });
        }
        self.figures = kept;
    }

    /// The looks on `figure`, each once, in a fixed order, with the family the library gives
    /// its condition (a dying figure's heartbeat in `DYING_FAMILY`); none on the dead.
    fn statuses(&self, figure: &FigureState<'_>) -> Vec<(Status, u32)> {
        let Some(manifest) = self.library.as_ref().filter(|_| figure.pose != Pose::Dead) else {
            return Vec::new();
        };
        let mut looks: BTreeMap<Status, u32> = BTreeMap::new();
        for condition in figure.conditions {
            if let Some(status) = Status::of_condition(condition) {
                let family = manifest
                    .conditions
                    .get(condition)
                    .map_or(STATUS_FAMILY, String::as_str);
                looks.entry(status).or_insert_with(|| self.family(family));
            }
        }
        if figure.pose == Pose::Down {
            looks.remove(&Status::Asleep);
            looks.insert(Status::Dying, self.family(DYING_FAMILY));
        }
        looks.into_iter().collect()
    }

    /// Draws the sprites, missiles and effects at `now_ms`, seen through the camera `set_camera`
    /// gave this frame, into `targets`.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DrawTargets<'_>,
        now_ms: f64,
    ) {
        let before_ms = self.last_frame_ms.unwrap_or(now_ms);
        self.last_frame_ms = Some(now_ms);
        let frame = self.play.build(now_ms, before_ms);
        self.log.entries.extend(self.play.take_log());
        let (sprites, sprites_before) = self.sprite_vertices(self.eye);
        let mut quads = frame.quads;
        self.dress_figures(&mut quads);
        self.dust(&mut quads, now_ms);
        if sprites.is_empty() && frame.missiles.is_empty() && quads.is_empty() {
            return;
        }
        let sprite_buffers = upload(device, "battlefield sprites", &sprites).zip(upload(
            device,
            "battlefield sprites before",
            &sprites_before,
        ));
        let missile_buffers = upload(device, "battlefield missiles", &frame.missiles).zip(upload(
            device,
            "battlefield missiles before",
            &frame.missiles_before,
        ));
        let piece_buffer = upload(device, "battlefield effects", &quads);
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
        for (pipeline, buffers) in [
            (&self.sprites, &sprite_buffers),
            (&self.solids, &missile_buffers),
        ] {
            if let Some(((now, count), (before, _))) = buffers {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, now.slice(..));
                pass.set_vertex_buffer(1, before.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }
        if let Some((buffer, count)) = &piece_buffer {
            pass.set_pipeline(&self.pieces);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }

    /// Each sprite seen from `eye`, and each of its vertices where it stood on the last frame.
    fn sprite_vertices(&mut self, eye: [f32; 3]) -> (Vec<SpriteVertex>, Vec<[f32; 3]>) {
        let aspect = self
            .library
            .as_ref()
            .map_or(1.0, |manifest| manifest.sprites.aspect());
        let mut now = Vec::new();
        let mut before = Vec::new();
        let mut stood = BTreeMap::new();
        for figure in &self.figures {
            add_sprite(&mut now, &figure.sprite, eye, aspect);
            let here = Stood {
                base: figure.sprite.base,
                heading: figure.sprite.heading,
                eye,
                bob_ms: figure.sprite.bob_ms,
            };
            let then = self.stood.get(&figure.id).copied().unwrap_or(here);
            let mut previous = Vec::new();
            let sprite_then = Sprite {
                base: then.base,
                heading: then.heading,
                bob_ms: then.bob_ms,
                ..figure.sprite
            };
            add_sprite(&mut previous, &sprite_then, then.eye, aspect);
            before.extend(
                previous
                    .iter()
                    .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
            );
            stood.insert(figure.id.clone(), here);
        }
        self.stood = stood;
        (now, before)
    }

    /// Each figure's contact shadow, the active one's beacon and every figure's looks.
    fn dress_figures(&self, quads: &mut Vec<VfxVertex>) {
        let beacon = |side: Side| match side {
            Side::Heroes => self.family(HERO_BEACON_FAMILY),
            Side::Enemies => self.family(ENEMY_BEACON_FAMILY),
        };
        for figure in &self.figures {
            let sprite = &figure.sprite;
            let bearer = Bearer {
                base: sprite.base,
                height_m: crate::figures::height_m(sprite.size),
                radius_m: f32::from(sprite.size.squares()) * BASE_RADIUS_M,
                standing: sprite.pose == Pose::Standing,
            };
            add_shadow(quads, 0, &bearer);
            if figure.active {
                add_beacon(quads, beacon(sprite.side), &bearer);
            }
            for (index, (status, family)) in figure.statuses.iter().enumerate() {
                add_status(quads, *status, *family, &bearer, index);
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
                strength: 0.5 + 0.5 * seed(6),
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
        // The shaders' clock wraps hourly, so its seconds keep their precision.
        let eye = [
            camera.eye[0],
            camera.eye[1],
            camera.eye[2],
            ((now_ms / 1000.0) % 3600.0) as f32,
        ];
        let size = [camera.width as f32, camera.height as f32, 0.0, 0.0];
        let mut bytes: Vec<u8> = camera
            .view_projection()
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .flat_map(|value| value.to_le_bytes())
            .collect();
        bytes.extend_from_slice(&self.family_table);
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
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: countersplat_render::DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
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
        let targets = [
            Some(wgpu::ColorTargetState {
                format: SCENE_FORMAT,
                blend: Some(premultiplied),
                write_mask: wgpu::ColorWrites::ALL,
            }),
            // Effects leave the velocity as it is: they glow sharp over the blur's smear.
            Some(wgpu::ColorTargetState {
                format: VELOCITY_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::empty(),
            }),
        ];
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
        self.pipeline(
            "battlefield missiles",
            ("vs_solid", "fs_solid"),
            &buffers,
            &Self::moving_targets(),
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
fn mip_levels(size: [u32; 2]) -> u32 {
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

/// A vertex buffer of `vertices`, and their count; `None` without any.
fn upload<const N: usize>(
    device: &wgpu::Device,
    label: &str,
    vertices: &[[f32; N]],
) -> Option<(wgpu::Buffer, u32)> {
    if vertices.is_empty() {
        return None;
    }
    let bytes: Vec<u8> = vertices
        .iter()
        .flatten()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage: wgpu::BufferUsages::VERTEX,
    });
    Some((buffer, vertices.len() as u32))
}
