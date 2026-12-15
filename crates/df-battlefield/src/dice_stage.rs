//! Authoritative throws run on the battle clock. Battle dice share the scene camera, depth,
//! motion vectors and grade. The creator's standalone preview keeps the tabletop backdrop.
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
use crate::app::Gpu;
use crate::camera::CameraFrame;
use crate::dice_floor::{FloorView, Landing, Point};
use crate::dice_mesh::{
    ATLAS_COLUMNS, ATLAS_ROWS, DiceVertex, GLYPHS, Material, RIM_HEIGHT_M, RIM_THICKNESS_M,
    die_triangles, kept_on_screen, tray_triangles,
};
use crate::dice_moment::{DiceCue, DicePace, DiceQueue, DiceSettled, Playing};
use crate::dice_roll::{NaturalRoll, RollKind};
use crate::dice_surround::{
    DiceSurround, TRAY_HEIGHT_SHARE, TRAY_LEFT_SHARE, TRAY_TOP_SHARE, TRAY_WIDTH_SHARE,
};
use crate::fetch;
use crate::focus::FigureBox;
use crate::motion_blur::VELOCITY_FORMAT;
use crate::vfx_stage::{DrawTargets, sprite_array, write_layer};
use crate::wire::{BattleView, GridView, Side, VfxLogEntry, VfxLogReport, vfx_log_address};

const SHADER: &str = include_str!("dice.wgsl");
/// The shader's globals: a matrix and four vectors.
const GLOBALS_BYTES: u64 = 128;
/// One die's uniform: two matrices and three vectors; the shader holds this many.
const DIE_FLOATS: usize = 44;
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
/// The veil's darkness over the battle while the tray is up (kept subtle so the 3D scene stays
/// legible at >= 75% luminance outside the tray).
const VEIL_DARKNESS: f32 = 0.22;
/// A thrown die fades in over this long; a set-aside die fades out over this long after the
/// reveal, to this presence; a kept die's glow rises over this long.
const APPEAR_MS: f32 = 90.0;
const SET_ASIDE_MS: f32 = 420.0;
const SET_ASIDE_PRESENCE: f32 = 0.28;
const GLOW_MS: f32 = 120.0;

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

pub struct BattleThrow<'a> {
    pub targets: &'a DrawTargets<'a>,
    pub camera: &'a CameraFrame,
    pub grid: Option<&'a GridView>,
    pub feet: &'a dyn Fn() -> Vec<crate::follow::Figure>,
    pub take: Option<crate::follow::Take>,
    pub fall_insert: bool,
    pub contact_view: &'a dyn Fn(RollKind) -> Option<CameraFrame>,
    pub css: [f32; 2],
    pub sun: Point,
}

struct RollFrame {
    key: MomentKey,
    landing: Landing,
    at_ms: f64,
    previous: [Mat4; MOST_DICE],
    contact_frame: usize,
    last_contact_ms: f64,
}

struct Mesh {
    buffer: wgpu::Buffer,
    count: u32,
    shadows: u32,
}

pub struct DiceStage {
    field: Option<RollFrame>,
    focus: Option<FigureBox>,
    preview: bool,
    queue: DiceQueue,
    surround: Option<DiceSurround>,
    scene: wgpu::RenderPipeline,
    underlay: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    dice: wgpu::Buffer,
    tray: Option<(wgpu::Buffer, u32)>,
    /// The playing moment's dice triangles, built for its key (sequence number, start).
    dice_mesh: Option<(MomentKey, Option<Mesh>)>,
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
        Self::create(device, queue, document, format, level, false)
    }

    pub fn preview(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self::create(device, queue, document, format, "", true)
    }

    fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
        level: &str,
        preview: bool,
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
            let targets = [
                Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: VELOCITY_FORMAT,
                    blend: None,
                    write_mask: if depth_write {
                        wgpu::ColorWrites::ALL
                    } else {
                        wgpu::ColorWrites::empty()
                    },
                }),
            ];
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
                    targets: if preview { &targets[..1] } else { &targets },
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
            "dice bodies",
            (
                "vertex_main",
                if preview {
                    "fragment_main"
                } else {
                    "fragment_field"
                },
            ),
            &buffers,
            true,
            wgpu::CompareFunction::LessEqual,
        );
        let underlay = if preview {
            pipeline(
                "dice preview veil",
                ("veil_vertex", "veil_fragment"),
                &[],
                false,
                wgpu::CompareFunction::Always,
            )
        } else {
            pipeline(
                "dice floor contact",
                ("vertex_main", "fragment_field"),
                &buffers,
                false,
                wgpu::CompareFunction::LessEqual,
            )
        };
        let tray = preview.then(|| {
            let vertices = tray_triangles();
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("dice preview tray"),
                contents: &vertex_bytes(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            (buffer, vertices.len() as u32)
        });
        Self {
            preview,
            queue: DiceQueue::default(),
            surround: if preview {
                None
            } else {
                DiceSurround::new(document)
            },
            scene,
            underlay,
            field: None,
            focus: None,
            bind_group,
            globals,
            dice,
            tray,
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

    /// One spatial tap for the strongest new floor contact. Scan the crossed
    /// simulation samples even if the display is running at 24 or 30 Hz.
    pub fn bounce(&mut self, now_ms: f64, width: f32) -> Option<(u64, f32, f32)> {
        let state = self.field.as_mut()?;
        let playing = self.queue.playing()?;
        let tracks = &playing.roll.throw.as_ref()?.dice;
        let ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
        let frame = (ms / df_battle_dice::wire::TRACK_FRAME_MS) as usize;
        let first = (state.contact_frame + 1).max(frame.saturating_sub(5));
        state.contact_frame = frame;
        if frame < first
            || state.last_contact_ms.is_finite()
            || playing.elapsed_ms(now_ms) < playing.times.throw_ms + 165.
        {
            return None;
        }
        let mut strongest = 0.;
        let mut pan = 0.;
        for (index, die) in playing.roll.dice.iter().enumerate() {
            for &track in &die.tracks {
                let Some(poses) = tracks.get(track).map(|t| &t.frames) else {
                    continue;
                };
                for at in first..=frame.min(poses.len().saturating_sub(2)) {
                    if let Some(hit) = crate::audio_cues::die_contact([
                        poses[at - 1][1],
                        poses[at][1],
                        poses[at + 1][1],
                    ]) && hit > strongest
                    {
                        strongest = hit;
                        pan = self
                            .points_scratch
                            .get(index)
                            .copied()
                            .flatten()
                            .map_or(0., |p| (2. * p[0] / width.max(1.) - 1.).clamp(-1., 1.));
                    }
                }
            }
        }
        if strongest < 0.25 {
            return None;
        }
        state.last_contact_ms = now_ms;
        Some((playing.roll.seq, pan, strongest))
    }

    pub fn record_contacts(
        &mut self,
        strikes: &[crate::vfx_play::Landing],
        now_ms: f64,
        melee: Option<u64>,
    ) {
        use crate::vfx_play::LandingKind;
        for (index, strike) in strikes.iter().enumerate() {
            if strike.kind == LandingKind::Strike
                && strike.hit.is_none()
                && let Some(target) = strike.target.as_deref()
                && !strikes[..index].iter().any(|s| s.seq == strike.seq)
            {
                self.queue.land_volley(
                    strike.seq,
                    target,
                    strikes[index..]
                        .iter()
                        .take_while(|s| s.seq == strike.seq)
                        .map(|s| s.at_ms),
                );
            }
            let area = matches!(strike.kind, LandingKind::Release { .. });
            if area || strike.kind == LandingKind::Strike {
                self.queue.land_damage(strike.seq, area, strike.at_ms);
                if !area && melee == Some(strike.seq) {
                    self.queue.align_melee(strike.seq, strike.at_ms);
                }
            }
        }
        if let Some(surround) = &mut self.surround {
            surround.record_contacts(strikes, now_ms);
        }
    }

    /// Queues the rolls of `battle` not taken yet and learns its combatants' names and sides, and
    /// whose turn it is (a passed turn's settled roll leaves the tray).
    pub fn offer(&mut self, battle: &BattleView, now_ms: f64) {
        if let Some(surround) = &mut self.surround {
            surround.set_turn(battle.active.as_deref());
            surround.track_melee(battle);
        }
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
            self.field = None;
            if let Some(surround) = &mut self.surround {
                surround.reset_contacts();
            }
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

    /// A local shader preview has no battle, server result or feed.
    pub fn preview_roll(&mut self, roll: crate::dice_roll::RollView, now_ms: f64) {
        if self.preview && self.queue.playing().is_none() && self.queue.waiting() == 0 {
            self.queue.enqueue(roll, DicePace::Full, now_ms);
        }
    }

    /// The attack whose card owns the screen, including its windup.
    pub fn attack_sequence(&self) -> Option<u64> {
        let playing = self.queue.playing()?;
        (playing.roll.kind == RollKind::Attack).then_some(playing.roll.seq)
    }

    /// The combatant whose single-target saving throw or death save currently owns the screen
    /// (including a queued save about to begin on the next step), so end-of-turn saves stay
    /// unified across camera, banner, and turn-order rail even after the server advances turns.
    pub fn active_save_roller(&self) -> Option<&str> {
        let roll = self
            .queue
            .playing()
            .map(|playing| &playing.roll)
            .or_else(|| self.queue.next_waiting())?;
        if roll.area_cast.is_some() {
            return None;
        }
        matches!(roll.kind, RollKind::SavingThrow | RollKind::DeathSave)
            .then(|| roll.roller.as_deref())
            .flatten()
    }

    /// The damage card can take over a frame before the camera's
    /// independent clock reaches the planned attack reveal.
    pub fn damage_source(&self) -> Option<u64> {
        match self.queue.playing()?.pace {
            DicePace::DamageAfterHit { seq, .. } => Some(seq),
            _ => None,
        }
    }

    pub fn focus(&self) -> Option<FigureBox> {
        self.focus
    }

    /// Log the actual throw samples even if the camera has left the dice
    /// behind. Projection alone cannot establish depth-buffer visibility.
    pub fn review_projection(
        &self,
        review: &mut crate::review::Review,
        css: [f32; 2],
        play_ms: f64,
    ) {
        let Some(p) = self.queue.playing() else {
            return;
        };
        let elapsed = p.elapsed_ms(play_ms);
        let phase = if elapsed < p.times.throw_ms {
            "queued"
        } else if elapsed < p.times.reveal_ms {
            "rolling"
        } else if elapsed < p.times.leave_ms {
            "result"
        } else {
            "leaving"
        };
        let mut inside = 0;
        let mut samples = String::new();
        use std::fmt::Write;
        for point in &self.points_scratch {
            if let Some([x, y]) = point {
                let x = x / css[0].max(1.);
                let y = y / css[1].max(1.);
                if (0.0..=1.).contains(&x) && (0.0..=1.).contains(&y) {
                    inside += 1;
                }
                let _ = write!(samples, "/{x:.3}_{y:.3}");
            } else {
                samples.push_str("/behind");
            }
        }
        review.note(
            p.roll.seq,
            "dice_screen",
            format!(
                "phase:{phase}/inside:{inside}/count:{}{samples}",
                p.roll.dice.len()
            ),
        );
    }

    pub fn draw_battle(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        shot: BattleThrow<'_>,
        now_ms: f64,
        page_ms: f64,
    ) {
        let target = TrayTarget {
            view: shot.targets.colour,
            size: [shot.camera.width, shot.camera.height],
            css: shot.css,
        };
        self.render(
            &gpu.device,
            &gpu.queue,
            encoder,
            &target,
            Some(&shot),
            (now_ms, page_ms),
        );
    }

    /// Standalone tabletop for the creator.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        now_ms: f64,
        page_ms: f64,
    ) {
        self.render(device, queue, encoder, target, None, (now_ms, page_ms));
    }

    fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        shot: Option<&BattleThrow<'_>>,
        (now_ms, page_ms): (f64, f64),
    ) {
        self.focus = None;
        let size = target.size;
        let before_key = self.queue.playing().map(moment_key);
        let mut camera = self.queue.playing().map(|playing| {
            place(
                playing,
                target,
                shot,
                now_ms,
                &mut self.field,
                &mut self.points_scratch,
            )
        });
        self.queue.advance(now_ms, &|index| {
            self.points_scratch.get(index).copied().flatten()
        });
        if self.queue.playing().map(moment_key) != before_key {
            camera = self.queue.playing().map(|playing| {
                place(
                    playing,
                    target,
                    shot,
                    now_ms,
                    &mut self.field,
                    &mut self.points_scratch,
                )
            });
        }
        // Finish a resolved lethal roll in the caption. The next lens
        // must not inherit translucent dice or their projected labels.
        let resolved_fall = shot.is_some_and(|s| s.fall_insert)
            && self.queue.playing().is_some_and(|playing| {
                playing.elapsed_ms(now_ms) >= playing.times.reveal_ms
                    && playing.roll.health.as_ref().is_some_and(|h| h.after == 0)
            });
        if let Some(surround) = &mut self.surround {
            surround.update(
                self.queue.playing(),
                now_ms,
                if resolved_fall {
                    &[]
                } else {
                    &self.points_scratch
                },
                &self.names,
            );
        }
        // The tray runs on the play clock; the log keeps the page's.
        let mut logged = self.queue.take_log();
        if self.preview {
            self.queue.take_cues();
            self.queue.take_settled();
        } else {
            VfxLogEntry::onto_page_clock(&mut logged, page_ms, now_ms);
            self.log.entries.extend(logged);
            self.flush_log(now_ms);
        }
        if resolved_fall {
            return;
        }
        let (Some(playing), Some(camera)) = (self.queue.playing(), camera) else {
            self.field = None;
            self.dice_mesh = None;
            return;
        };
        let key = (playing.roll.seq, playing.started_ms.to_bits());
        if self.dice_mesh.as_ref().map(|(shown, _)| *shown) != Some(key) {
            let mut vertices: Vec<DiceVertex> = playing
                .roll
                .throw
                .iter()
                .flat_map(|throw| throw.dice.iter().take(MOST_DICE).enumerate())
                .flat_map(|(index, track)| die_triangles(track.kind, &track.labels, index))
                .collect();
            let buffer = (!vertices.is_empty()).then(|| {
                // Shadows blend into the scene without occluding bodies or writing motion.
                let mut shadows = 0;
                if shot.is_some() {
                    let shadow = |v: &DiceVertex| v[9] == Material::Shadow as u32 as f32;
                    vertices.sort_by_key(|v| !shadow(v));
                    shadows = vertices.partition_point(shadow) as u32;
                }
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("dice tray dice"),
                    contents: &vertex_bytes(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                Mesh {
                    buffer,
                    count: vertices.len() as u32,
                    shadows,
                }
            });
            self.dice_mesh = Some((key, buffer));
        }
        if shot.is_some() && self.field.is_none() {
            return;
        }
        if shot.is_some() {
            let css = target.css;
            let points: Vec<_> = self
                .points_scratch
                .iter()
                .flatten()
                .map(|p| [p[0] / css[0].max(1.), p[1] / css[1].max(1.)])
                .collect();
            let aspect = css[0] / css[1].max(1.);
            self.focus = FigureBox::around(&points, aspect).map(|mut rect| {
                for (i, pad) in [0.075 / aspect.max(0.1), 0.075].into_iter().enumerate() {
                    rect.min[i] -= pad;
                    rect.max[i] += pad;
                }
                rect
            });
        }
        queue.write_buffer(
            &self.globals,
            0,
            &globals_bytes(&camera, playing, now_ms, shot),
        );
        let bytes = dice_bytes(
            playing,
            &self.sides,
            now_ms,
            &camera,
            self.field.as_mut(),
            shot.and_then(|s| s.grid),
        );
        queue.write_buffer(&self.dice, 0, &bytes);
        if shot.is_none() && self.depth.as_ref().map(|(_, shown)| *shown) != Some(size) {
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
        let Some(depth) = shot
            .map(|s| s.targets.depth)
            .or_else(|| self.depth.as_ref().map(|(v, _)| v))
        else {
            return;
        };
        let attachment = |view| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        };
        let colours = [
            Some(attachment(target.view)),
            shot.map(|s| attachment(s.targets.velocity)),
        ];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dice"),
            color_attachments: if shot.is_some() {
                &colours
            } else {
                &colours[..1]
            },
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: if self.preview {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: if self.preview {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        if let Some((tray, count)) = &self.tray {
            pass.set_pipeline(&self.underlay);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.scene);
            pass.set_vertex_buffer(0, tray.slice(..));
            pass.draw(0..*count, 0..1);
        }
        if let Some((_, Some(mesh))) = &self.dice_mesh {
            pass.set_vertex_buffer(0, mesh.buffer.slice(..));
            if mesh.shadows > 0 {
                pass.set_pipeline(&self.underlay);
                pass.draw(0..mesh.shadows, 0..1);
            }
            pass.set_pipeline(&self.scene);
            pass.draw(mesh.shadows..mesh.count, 0..1);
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

fn moment_key(playing: &Playing) -> MomentKey {
    (playing.roll.seq, playing.started_ms.to_bits())
}

/// Latch the landing on the release frame. Earlier, the establishing camera may still
/// be moving. After release, even a pan out of view cannot move a die on the floor.
fn place(
    playing: &Playing,
    target: &TrayTarget<'_>,
    shot: Option<&BattleThrow<'_>>,
    now_ms: f64,
    field: &mut Option<RollFrame>,
    out: &mut Vec<Option<[f32; 2]>>,
) -> TrayCamera {
    let camera = if let Some(shot) = shot {
        let frame = shot.camera;
        let key = moment_key(playing);
        if playing.elapsed_ms(now_ms) < playing.times.throw_ms {
            out.clear();
            *field = None;
            return TrayCamera {
                view_projection: frame.view_projection(),
                eye: frame.eye,
            };
        }
        if field.as_ref().is_none_or(|state| state.key != key) {
            // The reply pushes from a wide to a waist shot before
            // the d20 settles. Choose the ground once against that lens.
            use crate::dice_floor::Framing;
            let (framing, predict) = Framing::for_roll(shot.take, playing.roll.kind);
            let contact = if predict {
                (shot.contact_view)(playing.roll.kind)
            } else {
                None
            };
            let frame = contact.as_ref().unwrap_or(frame);
            let feet = (shot.feet)();
            let nearest = feet.iter().min_by(|a, b| {
                let distance = |p: &&crate::follow::Figure| {
                    (p.feet[0] - frame.target[0]).hypot(p.feet[2] - frame.target[2])
                };
                distance(a).total_cmp(&distance(b))
            });
            let view = FloorView {
                eye: frame.eye,
                view: frame.view,
                lens: [frame.projection[0], frame.projection[5]],
                grid: shot.grid,
                feet: &feet,
                framing,
                floor_m: nearest.map_or_else(
                    || shot.grid.map_or(frame.target[1] - 0.9, |g| g.origin_m[1]),
                    |p| p.feet[1],
                ),
            };
            // A landing clear in the close lens can sit on the defender's
            // feet at release. Probe both cameras before committing the track.
            let roll = playing.roll.throw.as_ref();
            let landing = if view.framing == Framing::FollowUp && contact.is_some() {
                let release = shot.camera;
                let opening = FloorView {
                    eye: release.eye,
                    view: release.view,
                    lens: [release.projection[0], release.projection[5]],
                    ..view
                };
                view.place_across_cut(roll, Some(&opening))
            } else {
                view.place(roll)
            };
            *field = Some(RollFrame {
                key,
                landing,
                previous: [[0.; 16]; MOST_DICE],
                contact_frame: 0,
                last_contact_ms: f64::NEG_INFINITY,
                at_ms: f64::NEG_INFINITY,
            });
        }
        TrayCamera {
            view_projection: frame.view_projection(),
            eye: frame.eye,
        }
    } else {
        tray_camera(playing, target.size, now_ms)
    };
    out.clear();
    let track_ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
    let css = target.css;
    out.extend(playing.roll.dice.iter().map(|die| {
        let track = playing
            .roll
            .throw
            .as_ref()?
            .dice
            .get(*die.tracks.first()?)?;
        let pose = pose_at(track, track_ms)?;
        let point = field.as_ref().map_or(pose.position_m, |f| {
            f.landing.world(pose.position_m, shot.and_then(|s| s.grid))
        });
        let [x, y] = project(&camera.view_projection, point)?;
        Some([(x + 1.0) * 0.5 * css[0], (1.0 - y) * 0.5 * css[1]])
    }));
    camera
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
    shot: Option<&BattleThrow<'_>>,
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
    let sun = shot.map_or([-0.45, 0.85, 0.35], |s| s.sun);
    let tail = [
        camera.eye[0],
        camera.eye[1],
        camera.eye[2],
        seconds,
        darkness,
        times.breath_share(elapsed_ms) * (1.0 - gone),
        flash,
        0.0,
        sun[0],
        sun[1],
        sun[2],
        if shot.is_some() { 1. } else { 0. },
        shot.map_or(0., |s| s.camera.width as f32),
        shot.map_or(0., |s| s.camera.height as f32),
        0.,
        0.,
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
    camera: &TrayCamera,
    mut field: Option<&mut RollFrame>,
    grid: Option<&GridView>,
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
        let leaving = if field.is_some() {
            let leaving = since(times.leave_ms, times.end_ms - times.leave_ms);
            if roll.health.as_ref().is_some_and(|bar| bar.after == 0) {
                leaving.max(since(times.reveal_ms + 455., 170.))
            } else {
                leaving
            }
        } else {
            0.
        };
        // An immediate damage roll can finish in five TV frames.
        // Show its first physics sample at full opacity on the handoff.
        let arrival =
            if field.is_some() && roll.kind == RollKind::Damage && elapsed_ms >= times.throw_ms {
                1.
            } else {
                since(times.throw_ms, APPEAR_MS)
            };
        let shown = arrival * (1. - leaving);
        let revealed = since(times.reveal_ms, SET_ASIDE_MS);
        let presence = if die.kept {
            shown
        } else {
            shown * (1.0 - revealed * (1.0 - SET_ASIDE_PRESENCE))
        };
        // The in-world result and the damage tag share one reveal frame.
        // A tetrahedron is read at a corner and has no upward numeral.
        let lit = if !die.kept {
            0.
        } else if field.is_some() && elapsed_ms >= times.reveal_ms {
            if die.sides == 4 { 0.16 } else { 1. }
        } else {
            since(times.reveal_ms, GLOW_MS)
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
            let rotation = quat_to_mat4(pose.rotation);
            let (model, previous, floor, scale) = if let Some(state) = field.as_deref_mut() {
                let landing = state.landing;
                let centre = landing.world(pose.position_m, grid);
                let model = mul(&translate(centre), &mul(&landing.rotation(), &rotation));
                let clip = mul(&camera.view_projection, &model);
                let last = std::mem::replace(&mut state.previous[track_index], clip);
                let previous = if (0.0..=120.).contains(&(now_ms - state.at_ms)) {
                    last
                } else {
                    clip
                };
                (
                    model,
                    previous,
                    centre[1] - pose.position_m[1] * landing.scale,
                    landing.scale,
                )
            } else {
                let model = mul(&translate(pose.position_m), &rotation);
                (model, mul(&camera.view_projection, &model), 0., 1.)
            };
            let base = track_index * DIE_FLOATS * 4;
            let extras = [
                body[0], body[1], body[2], presence, ink[0], ink[1], ink[2], glow, gold, cracks,
                floor, scale,
            ];
            for (index, value) in model.iter().chain(&extras).chain(&previous).enumerate() {
                let at = base + index * 4;
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    if let Some(state) = field {
        state.at_ms = now_ms;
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
                middle_y + font_pixels * 0.415,
                cell * 0.4,
                cell * 0.082,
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
