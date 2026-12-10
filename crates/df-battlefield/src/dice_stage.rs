//! The dice tray on the TV page: the queue of dice moments (`crate::dice_moment`), the words
//! around the tray (`crate::dice_surround`) and the tray itself, drawn with WebGPU over the
//! finished picture: a veil dims the battle, the tray slides up into the lower third, and the
//! server's thrown dice tumble along their tracks, their printed numbers from a numeral atlas.
//! The look is `dice.wgsl`; the triangles are `crate::dice_mesh`.
use std::collections::BTreeMap;

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{CanvasRenderingContext2d, Document, HtmlCanvasElement};
use wgpu::util::DeviceExt;

use countersplat_render::DEPTH_FORMAT;
use countersplat_render::camera::{Mat4, look_at, mul, perspective, quat_to_mat4, translate};
use df_battle_dice::playback::pose_at;
use df_battle_dice::wire::{TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM};

use crate::animator::TURN_EVENT;
use crate::dice_mesh::{
    ATLAS_COLUMNS, ATLAS_ROWS, DiceVertex, GLYPHS, RIM_HEIGHT_M, RIM_THICKNESS_M, die_triangles,
    kept_on_screen, tray_triangles,
};
use crate::dice_moment::{DiceCue, DicePace, DiceQueue, DiceSettled, Playing};
use crate::dice_roll::{NaturalRoll, RollKind};
use crate::dice_surround::{
    DiceSurround, TRAY_HEIGHT_SHARE, TRAY_LEFT_SHARE, TRAY_TOP_SHARE, TRAY_WIDTH_SHARE,
};
use crate::fetch;
use crate::vfx_stage::{sprite_array, write_layer};
use crate::wire::{BattleView, Side, VfxLogEntry, VfxLogReport, vfx_log_address};

const SHADER: &str = include_str!("dice.wgsl");
/// The shader's globals: a matrix and two vectors.
const GLOBALS_BYTES: u64 = 96;
/// One die's uniform: a matrix and three vectors; the shader holds this many.
const DIE_FLOATS: usize = 28;
const MOST_DICE: usize = 12;
/// One numeral cell of the atlas, in pixels.
const CELL_PIXELS: u32 = 128;
const LOG_EVERY_MS: f64 = 1000.0;
/// The camera: its vertical field of view, how high it looks down and from how far; the tray is
/// then fitted into its share of the page.
const FIELD_OF_VIEW: f32 = 0.45;
const ELEVATION: f32 = 0.86;
const CAMERA_DISTANCE_M: f32 = 11.0;
/// The held breath pushes the camera in on the kept dice by this share, held through the reveal
/// and let go over this long as the tray leaves.
const BREATH_PULL: f32 = 0.4;
const LEAVE_PULL_MS: f32 = 250.0;
/// The tray rises from this far below its place (in shares of the page's height) as it arrives
/// and sinks there as it leaves.
const SLIDE_SHARE: f32 = 0.9;
/// The veil's darkness over the battle while the tray is up.
const VEIL_DARKNESS: f32 = 0.62;
/// A thrown die fades in over this long; a set-aside die fades out over this long after the
/// reveal, to this presence; a kept die's glow rises over this long.
const APPEAR_MS: f32 = 90.0;
const SET_ASIDE_MS: f32 = 420.0;
const SET_ASIDE_PRESENCE: f32 = 0.28;
const GLOW_MS: f32 = 320.0;

/// A hero's die: ivory with navy numbers; a foe's: obsidian with brass numbers.
const HERO_BODY: [f32; 3] = [0.84, 0.79, 0.68];
const HERO_INK: [f32; 3] = [0.06, 0.1, 0.28];
const FOE_BODY: [f32; 3] = [0.06, 0.06, 0.08];
const FOE_INK: [f32; 3] = [0.86, 0.64, 0.32];

/// A moment: its roll's sequence number and its start's bits.
type MomentKey = (u64, u64);

/// The finished picture the tray is drawn over: its view, its size in pixels and in CSS pixels.
#[derive(Clone, Copy)]
pub struct TrayTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub size: [u32; 2],
    pub css: [f32; 2],
}

pub struct DiceStage {
    queue: DiceQueue,
    surround: Option<DiceSurround>,
    scene: wgpu::RenderPipeline,
    veil: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    dice: wgpu::Buffer,
    tray: wgpu::Buffer,
    tray_count: u32,
    /// The playing moment's dice triangles, built for its key (sequence number, start).
    dice_mesh: Option<(MomentKey, Option<(wgpu::Buffer, u32)>)>,
    depth: Option<(wgpu::TextureView, [u32; 2])>,
    /// Each combatant's name and side, by id, from the newest battle.
    names: BTreeMap<String, String>,
    /// Whether a view was offered yet: the first one's older rolls are passed over.
    offered_any: bool,
    sides: BTreeMap<String, Side>,
    level: String,
    log: VfxLogReport,
    log_sent_ms: f64,
    points_scratch: Vec<Option<[f32; 2]>>,
}

impl DiceStage {
    /// The tray for level `level`, drawn into targets of `format`; its numbers are drawn on
    /// `document`'s canvas once.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
        level: &str,
    ) -> Self {
        let uniform = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let globals = uniform("dice tray globals", GLOBALS_BYTES);
        let dice = uniform("dice tray dice", (DIE_FLOATS * 4 * MOST_DICE) as u64);
        let atlas_size = [ATLAS_COLUMNS * CELL_PIXELS, ATLAS_ROWS * CELL_PIXELS];
        let atlas = sprite_array(device, atlas_size, 1);
        if let Some(rgba) = numeral_atlas(document, atlas_size) {
            write_layer(queue, &atlas, atlas_size, 0, &rgba);
        }
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("dice tray numbers"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let uniform_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dice tray bindings"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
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
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dice tray bindings"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: dice.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dice tray shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("dice tray pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32, 4 => Float32,
            5 => Float32
        ];
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<DiceVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let pipeline = |label, entries: (&str, &str), buffers, depth_write, compare| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entries.0),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entries.1),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let scene = pipeline(
            "dice tray",
            ("vertex_main", "fragment_main"),
            &buffers,
            true,
            wgpu::CompareFunction::LessEqual,
        );
        let veil = pipeline(
            "dice tray veil",
            ("veil_vertex", "veil_fragment"),
            &[],
            false,
            wgpu::CompareFunction::Always,
        );
        let tray_vertices = tray_triangles();
        let tray = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dice tray"),
            contents: &vertex_bytes(&tray_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Self {
            queue: DiceQueue::default(),
            surround: DiceSurround::new(document),
            scene,
            veil,
            bind_group,
            globals,
            dice,
            tray,
            tray_count: tray_vertices.len() as u32,
            dice_mesh: None,
            depth: None,
            names: BTreeMap::new(),
            offered_any: false,
            sides: BTreeMap::new(),
            level: level.to_owned(),
            log: VfxLogReport::default(),
            log_sent_ms: 0.0,
            points_scratch: Vec::new(),
        }
    }

    /// Keeps moments of `kind` waiting: the opening holds the initiative throw for its beat.
    pub fn hold_kind(&mut self, kind: RollKind) {
        self.queue.hold_kind(kind);
    }

    /// Lets moments of `kind` play again from `now_ms`.
    pub fn release_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.queue.release_kind(kind, now_ms);
    }

    /// Lets go of `kind` and drops its moments (`DiceQueue::drop_kind`).
    pub fn drop_kind(&mut self, kind: RollKind, now_ms: f64) {
        self.queue.drop_kind(kind, now_ms);
    }

    /// When each roll waiting or playing shows its result (`DiceQueue::reveals`).
    pub fn reveals(&self, now_ms: f64) -> Vec<(u64, f64)> {
        self.queue.reveals(now_ms)
    }

    /// The dice that came to rest since the last call, with their page points (at most the
    /// newest 64 wait).
    pub fn take_settled(&mut self) -> Vec<DiceSettled> {
        self.queue.take_settled()
    }

    /// The moments' sound cues since the last call (`DiceQueue::take_cues`), for the page's sound.
    pub fn take_cues(&mut self) -> Vec<(u64, DiceCue)> {
        self.queue.take_cues()
    }

    /// Queues the rolls of `battle` not taken yet and learns its combatants' names and sides.
    pub fn offer(&mut self, battle: &BattleView, now_ms: f64) {
        self.names = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
            .collect();
        self.sides = battle
            .combatants
            .iter()
            .map(|combatant| (combatant.id.clone(), combatant.side))
            .collect();
        let behind = self.offered_any && self.queue.is_behind(&battle.dice_rolls);
        if behind {
            // The battle began again or a replay moved back: nothing queued plays, and no
            // earlier roll plays again.
            self.queue.restart(now_ms);
        }
        if let Some(turn_seq) = battle
            .feed
            .iter()
            .rev()
            .find(|line| line.kind == TURN_EVENT)
            .map(|line| line.seq)
        {
            self.queue
                .skip_stale_initiative(turn_seq, battle.opening.is_some(), now_ms);
        }
        if self.offered_any && !behind {
            self.queue.offer(&battle.dice_rolls, now_ms);
        } else {
            // A page opened mid-fight, a restarted battle or a replay moved back starts with the
            // next roll; only an opening that is still to play keeps its initiative throw.
            let opening = battle.opening.is_some();
            self.queue.offer_first(
                &battle.dice_rolls,
                &|roll| opening && roll.kind == RollKind::Initiative,
                now_ms,
            );
            self.offered_any = true;
        }
    }

    /// Moves the moments to `now_ms` (the play clock) and draws the playing one over `target`,
    /// then sends the tray's log lines, on the page's clock (`page_ms` now).
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        now_ms: f64,
        page_ms: f64,
    ) {
        let TrayTarget {
            view: target,
            size,
            css,
        } = *target;
        let before_key = self
            .queue
            .playing()
            .map(|playing| (playing.roll.seq, playing.started_ms.to_bits()));
        fill_die_points(
            self.queue.playing(),
            size,
            css,
            now_ms,
            &mut self.points_scratch,
        );
        self.queue.advance(now_ms, &|index| {
            self.points_scratch.get(index).copied().flatten()
        });
        let after_key = self
            .queue
            .playing()
            .map(|playing| (playing.roll.seq, playing.started_ms.to_bits()));
        if after_key != before_key {
            fill_die_points(
                self.queue.playing(),
                size,
                css,
                now_ms,
                &mut self.points_scratch,
            );
        }
        if let Some(surround) = &mut self.surround {
            surround.update(
                self.queue.playing(),
                now_ms,
                &self.points_scratch,
                &self.names,
            );
        }
        // The tray runs on the play clock; the log keeps the page's.
        let mut logged = self.queue.take_log();
        VfxLogEntry::onto_page_clock(&mut logged, page_ms, now_ms);
        self.log.entries.extend(logged);
        self.flush_log(now_ms);
        let Some(playing) = self.queue.playing() else {
            self.dice_mesh = None;
            return;
        };
        let key = (playing.roll.seq, playing.started_ms.to_bits());
        if self.dice_mesh.as_ref().map(|(shown, _)| *shown) != Some(key) {
            let vertices: Vec<DiceVertex> = playing
                .roll
                .throw
                .iter()
                .flat_map(|throw| throw.dice.iter().take(MOST_DICE).enumerate())
                .flat_map(|(index, track)| die_triangles(track.kind, &track.labels, index))
                .collect();
            let buffer = (!vertices.is_empty()).then(|| {
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("dice tray dice"),
                    contents: &vertex_bytes(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (buffer, vertices.len() as u32)
            });
            self.dice_mesh = Some((key, buffer));
        }
        let camera = tray_camera(playing, size, now_ms);
        queue.write_buffer(&self.globals, 0, &globals_bytes(&camera, playing, now_ms));
        queue.write_buffer(&self.dice, 0, &dice_bytes(playing, &self.sides, now_ms));
        if self.depth.as_ref().map(|(_, shown)| *shown) != Some(size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("dice tray depth"),
                size: wgpu::Extent3d {
                    width: size[0].max(1),
                    height: size[1].max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((texture.create_view(&Default::default()), size));
        }
        let Some((depth, _)) = &self.depth else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dice tray"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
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
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_pipeline(&self.veil);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&self.scene);
        pass.set_vertex_buffer(0, self.tray.slice(..));
        pass.draw(0..self.tray_count, 0..1);
        if let Some((_, Some((buffer, count)))) = &self.dice_mesh {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }

    /// Sends the tray's log lines at most every `LOG_EVERY_MS`; a report the host does not take
    /// is dropped, not retried.
    fn flush_log(&mut self, now_ms: f64) {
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
            // The fight goes on without its tray log; the host records what reaches it.
            let _ = fetch::post_text(&address, &body).await;
        });
    }
}

/// Where each die of the playing roll is on the page, in CSS pixels, written into `out`.
fn fill_die_points(
    playing: Option<&Playing>,
    size: [u32; 2],
    css: [f32; 2],
    now_ms: f64,
    out: &mut Vec<Option<[f32; 2]>>,
) {
    out.clear();
    let Some(playing) = playing else {
        return;
    };
    let camera = tray_camera(playing, size, now_ms);
    let track_ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
    out.extend(playing.roll.dice.iter().map(|die| {
        let track = playing
            .roll
            .throw
            .as_ref()?
            .dice
            .get(*die.tracks.first()?)?;
        let pose = pose_at(track, track_ms)?;
        let [x, y] = project(&camera.view_projection, pose.position_m)?;
        Some([(x + 1.0) * 0.5 * css[0], (1.0 - y) * 0.5 * css[1]])
    }));
}

struct TrayCamera {
    view_projection: Mat4,
    eye: [f32; 3],
}

/// The camera on the tray for `playing` at `now_ms`, placed so the tray fills its share of a
/// page `size` pixels: it pulls in on the held breath, and the tray slides in and out.
fn tray_camera(playing: &Playing, size: [u32; 2], now_ms: f64) -> TrayCamera {
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let times = &playing.times;
    let aspect = size[0] as f32 / size[1].max(1) as f32;
    let target = [0.0, 0.0, 0.0];
    let eye = [
        0.0,
        CAMERA_DISTANCE_M * ELEVATION.sin(),
        CAMERA_DISTANCE_M * ELEVATION.cos(),
    ];
    let seen = mul(
        &perspective(FIELD_OF_VIEW, aspect, 0.1, 60.0),
        &look_at(eye, target, [0.0, 1.0, 0.0]),
    );
    // The rim's outer corners, on the page, fitted into the tray's share of it.
    let (length, width) = (
        TRAY_HALF_LENGTH_MM / 1000.0 + RIM_THICKNESS_M,
        TRAY_HALF_WIDTH_MM / 1000.0 + RIM_THICKNESS_M,
    );
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for x in [-length, length] {
        for y in [0.0, RIM_HEIGHT_M] {
            for z in [-width, width] {
                if let Some(point) = project(&seen, [x, y, z]) {
                    for axis in 0..2 {
                        low[axis] = low[axis].min(point[axis]);
                        high[axis] = high[axis].max(point[axis]);
                    }
                }
            }
        }
    }
    let spread = [
        (high[0] - low[0]).max(f32::EPSILON),
        (high[1] - low[1]).max(f32::EPSILON),
    ];
    let middle = [(high[0] + low[0]) * 0.5, (high[1] + low[1]) * 0.5];
    let fit = (2.0 * TRAY_WIDTH_SHARE / spread[0]).min(2.0 * TRAY_HEIGHT_SHARE / spread[1]);
    // The held breath pushes in on the kept dice, and the reveal holds there until the tray
    // leaves; a compact moment's many dice stay framed whole.
    let held = if elapsed_ms >= times.reveal_ms {
        1.0 - ((elapsed_ms - times.leave_ms) / LEAVE_PULL_MS).clamp(0.0, 1.0)
    } else {
        times.breath_share(elapsed_ms)
    };
    let pull = if playing.pace == DicePace::Compact {
        0.0
    } else {
        BREATH_PULL * held * (2.0 - held)
    };
    let scale = fit;
    let arriving = 1.0 - (elapsed_ms / times.throw_ms.max(1.0)).clamp(0.0, 1.0);
    let leaving =
        ((elapsed_ms - times.leave_ms) / (times.end_ms - times.leave_ms).max(1.0)).clamp(0.0, 1.0);
    let slide = SLIDE_SHARE * 2.0 * (arriving * arriving + leaving * leaving);
    let centre = [
        2.0 * (TRAY_LEFT_SHARE + TRAY_WIDTH_SHARE * 0.5) - 1.0,
        1.0 - 2.0 * (TRAY_TOP_SHARE + TRAY_HEIGHT_SHARE * 0.5) - slide,
    ];
    let placed: Mat4 = [
        scale,
        0.0,
        0.0,
        0.0,
        0.0,
        scale,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        centre[0] - scale * middle[0],
        centre[1] - scale * middle[1],
        0.0,
        1.0,
    ];
    let fitted = mul(&placed, &seen);
    let focus = kept_middle(playing, now_ms)
        .and_then(|point| project(&fitted, point))
        .unwrap_or(centre);
    let zoom = 1.0 + pull;
    // The kept dice drift toward the tray's middle as the camera pushes in on them.
    let drift = if pull > 0.0 { held } else { 0.0 };
    let aim = [
        focus[0] + (centre[0] - focus[0]) * drift,
        focus[1] + (centre[1] - focus[1]) * drift,
    ];
    let mut pushed: Mat4 = [
        zoom,
        0.0,
        0.0,
        0.0,
        0.0,
        zoom,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        aim[0] - focus[0] * zoom,
        aim[1] - focus[1] * zoom,
        0.0,
        1.0,
    ];
    // Pushed in on dice near its rim, the tray would run past the screen's edge: it moves back
    // inside the safe area.
    let shown = mul(&pushed, &fitted);
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for x in [-length, length] {
        for y in [0.0, RIM_HEIGHT_M] {
            for z in [-width, width] {
                if let Some(point) = project(&shown, [x, y, z]) {
                    for axis in 0..2 {
                        low[axis] = low[axis].min(point[axis]);
                        high[axis] = high[axis].max(point[axis]);
                    }
                }
            }
        }
    }
    let shift = kept_on_screen(low, high, slide);
    pushed[12] += shift[0];
    pushed[13] += shift[1];
    TrayCamera {
        view_projection: mul(&pushed, &fitted),
        eye,
    }
}

/// The middle of the playing roll's kept dice at `now_ms`, in tray metres.
fn kept_middle(playing: &Playing, now_ms: f64) -> Option<[f32; 3]> {
    let throw = playing.roll.throw.as_ref()?;
    let track_ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
    let mut sum = [0.0_f32; 3];
    let mut count = 0_u32;
    for die in playing.roll.dice.iter().filter(|die| die.kept) {
        for &index in &die.tracks {
            if let Some(pose) = throw
                .dice
                .get(index)
                .and_then(|track| pose_at(track, track_ms))
            {
                sum[0] += pose.position_m[0];
                sum[1] += pose.position_m[1];
                sum[2] += pose.position_m[2];
                count += 1;
            }
        }
    }
    let count = count as f32;
    (count > 0.0).then(|| [sum[0] / count, sum[1] / count, sum[2] / count])
}

/// The page point (-1 to 1, y up) of tray point `point`; `None` behind the camera.
fn project(matrix: &Mat4, point: [f32; 3]) -> Option<[f32; 2]> {
    let row = |index: usize| {
        matrix[index] * point[0]
            + matrix[4 + index] * point[1]
            + matrix[8 + index] * point[2]
            + matrix[12 + index]
    };
    let w = row(3);
    (w > f32::EPSILON).then(|| [row(0) / w, row(1) / w])
}

fn globals_bytes(
    camera: &TrayCamera,
    playing: &Playing,
    now_ms: f64,
) -> [u8; GLOBALS_BYTES as usize] {
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let times = &playing.times;
    let arrived = (elapsed_ms / times.throw_ms.max(1.0)).clamp(0.0, 1.0);
    let gone =
        ((elapsed_ms - times.leave_ms) / (times.end_ms - times.leave_ms).max(1.0)).clamp(0.0, 1.0);
    let darkness = VEIL_DARKNESS * arrived * (1.0 - gone);
    let flash = 1.0 - ((elapsed_ms - times.reveal_ms) / 300.0).clamp(0.0, 1.0);
    let flash = if elapsed_ms >= times.reveal_ms {
        flash
    } else {
        0.0
    };
    let seconds = ((now_ms / 1000.0) % 3600.0) as f32;
    let tail = [
        camera.eye[0],
        camera.eye[1],
        camera.eye[2],
        seconds,
        darkness,
        times.breath_share(elapsed_ms) * (1.0 - gone),
        flash,
        0.0,
    ];
    let mut bytes = [0_u8; GLOBALS_BYTES as usize];
    for (index, value) in camera.view_projection.iter().chain(&tail).enumerate() {
        let at = index * 4;
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Each thrown die's place, turn and look at `now_ms`, by track.
fn dice_bytes(
    playing: &Playing,
    sides: &BTreeMap<String, Side>,
    now_ms: f64,
) -> [u8; DIE_FLOATS * 4 * MOST_DICE] {
    let roll = &playing.roll;
    let times = &playing.times;
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let track_ms = times.track_ms(elapsed_ms);
    let since = |from_ms: f32, over_ms: f32| ((elapsed_ms - from_ms) / over_ms).clamp(0.0, 1.0);
    let mut bytes = [0_u8; DIE_FLOATS * 4 * MOST_DICE];
    let Some(throw) = &roll.throw else {
        return bytes;
    };
    for die in &roll.dice {
        let roller = die.roller.as_ref().or(roll.roller.as_ref());
        let foe = roller.and_then(|id| sides.get(id)) == Some(&Side::Enemies);
        let (body, ink) = if foe {
            (FOE_BODY, FOE_INK)
        } else {
            (HERO_BODY, HERO_INK)
        };
        let shown = since(times.throw_ms, APPEAR_MS);
        let revealed = since(times.reveal_ms, SET_ASIDE_MS);
        let presence = if die.kept {
            shown
        } else {
            shown * (1.0 - revealed * (1.0 - SET_ASIDE_PRESENCE))
        };
        let lit = if die.kept {
            since(times.reveal_ms, GLOW_MS)
        } else {
            0.0
        };
        let natural = roll.natural.filter(|_| die.kept && die.sides == 20);
        let gold = if natural == Some(NaturalRoll::Twenty) {
            lit
        } else {
            0.0
        };
        let cracks = if natural == Some(NaturalRoll::One) {
            lit
        } else {
            0.0
        };
        let glow = lit
            * if natural == Some(NaturalRoll::One) {
                0.0
            } else {
                0.45
            };
        for track_index in die
            .tracks
            .iter()
            .copied()
            .filter(|index| *index < MOST_DICE)
        {
            let Some(pose) = throw
                .dice
                .get(track_index)
                .and_then(|track| pose_at(track, track_ms))
            else {
                continue;
            };
            let model = mul(&translate(pose.position_m), &quat_to_mat4(pose.rotation));
            let base = track_index * DIE_FLOATS * 4;
            let extras = [
                body[0], body[1], body[2], presence, ink[0], ink[1], ink[2], glow, gold, cracks,
                0.0, 0.0,
            ];
            for (index, value) in model.iter().chain(&extras).enumerate() {
                let at = base + index * 4;
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    bytes
}

fn float_bytes(floats: &[f32]) -> Vec<u8> {
    floats
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn vertex_bytes(vertices: &[DiceVertex]) -> Vec<u8> {
    float_bytes(&vertices.concat())
}

/// The numeral atlas: each of `GLYPHS` in white on clear, one per cell, drawn by the page's 2D
/// canvas; `None` when the page refuses one (the dice then show no numbers).
fn numeral_atlas(document: &Document, size: [u32; 2]) -> Option<Vec<u8>> {
    let canvas: HtmlCanvasElement = document.create_element("canvas").ok()?.dyn_into().ok()?;
    canvas.set_width(size[0]);
    canvas.set_height(size[1]);
    let context: CanvasRenderingContext2d = canvas.get_context("2d").ok()??.dyn_into().ok()?;
    context.set_fill_style_str("#ffffff");
    context.set_text_align("center");
    context.set_text_baseline("middle");
    let cell = f64::from(CELL_PIXELS);
    for (index, glyph) in GLYPHS.iter().enumerate() {
        let (text, underlined) = match glyph.strip_suffix('_') {
            Some(text) => (text, true),
            None => (*glyph, false),
        };
        let column = f64::from(index as u32 % ATLAS_COLUMNS);
        let row = f64::from(index as u32 / ATLAS_COLUMNS);
        let (middle_x, middle_y) = ((column + 0.5) * cell, (row + 0.5) * cell);
        let mut font_pixels = cell * 0.74;
        context.set_font(&numeral_font(font_pixels));
        let width = context.measure_text(text).ok()?.width();
        if width > cell * 0.86 {
            font_pixels *= cell * 0.86 / width;
            context.set_font(&numeral_font(font_pixels));
        }
        context.fill_text(text, middle_x, middle_y).ok()?;
        if underlined {
            context.fill_rect(
                middle_x - cell * 0.2,
                middle_y + font_pixels * 0.42,
                cell * 0.4,
                cell * 0.06,
            );
        }
    }
    let pixels = context
        .get_image_data(0.0, 0.0, f64::from(size[0]), f64::from(size[1]))
        .ok()?;
    Some(pixels.data().0)
}

fn numeral_font(pixels: f64) -> String {
    format!("700 {pixels:.0}px 'Palatino Linotype', 'Book Antiqua', Palatino, serif")
}
