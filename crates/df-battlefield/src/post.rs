//! The post pass: the scene (splats, figures, effects) is drawn into a linear half-float picture,
//! optionally blurred by the motion blur (`motion_blur`) into a second one, and this pass draws it
//! onto the screen in one full-screen composite: the tilt-shift (two half-resolution passes blur
//! the picture across then down, each pixel by a radius that grows with its distance from the
//! focus band, only while the tilt-shift is on; the composite blends sharp and blurred by that
//! distance, and keeps the figures' boxes sharp, `focus`), then the colour grade (`grade`,
//! `wire::GradeSettings`) in linear light: exposure, white balance in LMS cone space, contrast
//! round 18% grey, the tonemap, lift/gamma/gain,
//! saturation and vibrance, the split tone and the vignette, then the patina (`patina`: motes,
//! shafts, a warm falloff, and film grain in sRGB steps), dithered in sRGB steps so gradients do
//! not band. The screen's sRGB view encodes the result. Labels are HTML above the canvas, so
//! they stay sharp. The vendored renderer's post-processing is its game's own composition, so the
//! page has its own pass.
use crate::controls::{ControlPanel, Slider, Toggle};
use crate::focus::{FIGURE_FEATHER, FigureBox, MAX_FIGURES};
use crate::grade::white_balance;
use crate::wire::{GradeSettings, PatinaSettings, TiltShiftSettings, Tonemap};

/// The scene pictures' format: linear light with room above white for the tonemap.
pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const SHADER: &str = include_str!("post.wgsl");

/// The look uniform holds seventeen vec4s followed by sixteen figure boxes.
const LOOK_BYTES: u64 = 528;

/// Which scene picture the composite shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The scene as drawn.
    Scene,
    /// The scene after the motion blur.
    Moved,
}

/// What the composite does this frame.
pub struct Finish<'a> {
    /// The tilt-shift, its band centred at `centre` (a share of the screen height from the top),
    /// with the boxes of the `figures` it keeps sharp (`focus`, at most `focus::MAX_FIGURES`).
    pub tilt: &'a TiltShiftSettings,
    pub centre: f32,
    pub lens: [[f32; 4]; 2],
    pub figures: &'a [FigureBox],
    pub grade: &'a GradeSettings,
    /// Shows the picture without the grade (the velocity view).
    pub raw: bool,
    /// The patina's numbers (`patina::uniform`).
    pub patina: [[f32; 4]; 4],
}

/// The patina section of the tool panel: its switch and amounts, starting from the scene's own
/// (`post.patina` in its manifest). The sun and the edge's tint stay the scene's.
pub struct PatinaControls {
    enabled: Toggle,
    dust: Slider,
    dust_px: Slider,
    rays: Slider,
    grain: Slider,
    vignette: Slider,
    pause_vignette: Slider,
    scene: PatinaSettings,
}

impl PatinaControls {
    pub fn new(panel: &mut ControlPanel, settings: &PatinaSettings) -> Option<Self> {
        let section = panel.section("Patina")?;
        Some(Self {
            enabled: panel.toggle(&section, "On", settings.enabled)?,
            dust: panel.slider(&section, "Dust", (0.0, 1.5, 0.05), 2, settings.dust)?,
            dust_px: panel.slider(&section, "Mote px", (1.0, 16.0, 0.5), 1, settings.dust_px)?,
            rays: panel.slider(&section, "Light shafts", (0.0, 1.5, 0.05), 2, settings.rays)?,
            grain: panel.slider(&section, "Grain", (0.0, 0.15, 0.005), 3, settings.grain)?,
            vignette: panel.slider(&section, "Falloff", (0.0, 1.0, 0.02), 2, settings.vignette)?,
            pause_vignette: panel.slider(
                &section,
                "Pause falloff",
                (0.0, 1.0, 0.02),
                2,
                settings.pause_vignette,
            )?,
            scene: *settings,
        })
    }

    /// The patina the controls show.
    pub fn read(&self) -> PatinaSettings {
        PatinaSettings {
            enabled: self.enabled.on(),
            dust: self.dust.value(),
            dust_px: self.dust_px.value(),
            rays: self.rays.value(),
            grain: self.grain.value(),
            vignette: self.vignette.value(),
            pause_vignette: self.pause_vignette.value(),
            ..self.scene
        }
    }
}

/// The scene pictures for this frame.
pub struct Pictures {
    pub scene: wgpu::TextureView,
    pub moved: wgpu::TextureView,
}

/// Number of progressive HDR bloom pyramid levels (1/2 -> 1/4 -> 1/8 -> 1/16 -> 1/32).
const BLOOM_LEVELS: usize = 5;
/// Default cinema bloom composite intensity (subtle photographic halation around HDR highlights).
const DEFAULT_BLOOM_STRENGTH: f32 = 0.14;
/// Default linear HDR luminance threshold where soft-knee bloom begins.
const DEFAULT_BLOOM_THRESHOLD: f32 = 1.35;

/// The pass's pictures at one size.
struct Targets {
    size: (u32, u32),
    scene: wgpu::TextureView,
    moved: wgpu::TextureView,
    across_view: wgpu::TextureView,
    down_view: wgpu::TextureView,
    bloom_views: [wgpu::TextureView; BLOOM_LEVELS],
    /// The across blur and composite bindings, from the scene and from the moved scene.
    across: [wgpu::BindGroup; 2],
    down: wgpu::BindGroup,
    bloom_prefilter: [wgpu::BindGroup; 2],
    bloom_down: [wgpu::BindGroup; BLOOM_LEVELS - 1],
    bloom_up: [wgpu::BindGroup; BLOOM_LEVELS - 1],
    composite: [wgpu::BindGroup; 2],
}

/// The post pass.
pub struct PostPass {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blur: wgpu::RenderPipeline,
    bloom_prefilter: wgpu::RenderPipeline,
    bloom_down: wgpu::RenderPipeline,
    bloom_up: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    across_look: wgpu::Buffer,
    down_look: wgpu::Buffer,
    bloom: f32,
    bloom_threshold: f32,
    edge_strength: f32,
    edge_slider: Option<Slider>,
    film_strength: f32,
    high_fantasy: bool,
    targets: Option<Targets>,
}

impl PostPass {
    /// The pass for a screen whose view is in `screen_format`.
    pub fn new(device: &wgpu::Device, screen_format: wgpu::TextureFormat) -> Self {
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post bindings"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline =
            |entry: &str, target: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let additive = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        });
        let look_buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("post look"),
                size: LOOK_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("post sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            blur: pipeline("fs_blur", SCENE_FORMAT, None),
            bloom_prefilter: pipeline("fs_bloom_prefilter", SCENE_FORMAT, None),
            bloom_down: pipeline("fs_bloom_down", SCENE_FORMAT, None),
            bloom_up: pipeline("fs_bloom_up", SCENE_FORMAT, additive),
            composite: pipeline("fs_composite", screen_format, None),
            layout,
            across_look: look_buffer(),
            down_look: look_buffer(),
            bloom: DEFAULT_BLOOM_STRENGTH,
            bloom_threshold: DEFAULT_BLOOM_THRESHOLD,
            edge_strength: 0.0,
            edge_slider: None,
            film_strength: 0.0,
            high_fantasy: false,
            targets: None,
        }
    }

    /// Complement figure MSAA on single-sampled geometry such as cloth and dice.
    pub fn scene_edges(&mut self, panel: &mut ControlPanel, strength: f32) {
        self.edge_strength = strength.clamp(0., 1.);
        self.edge_slider = panel.section("Scene edges").and_then(|section| {
            panel.slider(&section, "Smoothing", (0., 1., 0.05), 2, self.edge_strength)
        });
    }

    pub fn read_edges(&mut self) {
        if let Some(slider) = &self.edge_slider {
            self.edge_strength = slider.value().clamp(0., 1.);
        }
    }

    /// Crossfade from the stage grade to the creator film response.
    pub fn set_film(&mut self, strength: f32, high_fantasy: bool) {
        self.high_fantasy = high_fantasy;
        self.film_strength = strength.clamp(0.0, 1.0);
    }

    /// Sets the linear-HDR cinema bloom intensity (`0.0` off .. `0.8` heavy halation).
    pub fn set_bloom(&mut self, strength: f32) {
        self.bloom = strength.clamp(0.0, 1.0);
    }

    /// The pictures the scene is drawn into this frame, `width` by `height` (made again when the
    /// size changed).
    pub fn pictures(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        depth: &wgpu::TextureView,
    ) -> Pictures {
        let targets = match self.targets.take() {
            Some(targets) if targets.size == (width, height) => targets,
            _ => self.make_targets(device, width, height, depth),
        };
        let pictures = Pictures {
            scene: targets.scene.clone(),
            moved: targets.moved.clone(),
        };
        self.targets = Some(targets);
        pictures
    }

    fn make_targets(
        &self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        depth: &wgpu::TextureView,
    ) -> Targets {
        let picture = |label, size: (u32, u32), extra_usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: SCENE_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | extra_usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let half = ((width / 2).max(1), (height / 2).max(1));
        // Atmosphere samples a copy of the full scene before compositing fog.
        let scene = picture(
            "post scene",
            (width, height),
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        );
        let none = wgpu::TextureUsages::empty();
        let moved = picture("post moved scene", (width, height), none);
        let across_view = picture("post tilt across", half, none);
        let down_view = picture("post tilt down", half, none);
        let bloom_views: [wgpu::TextureView; BLOOM_LEVELS] = std::array::from_fn(|level| {
            let shift = (level + 1) as u32;
            let sz = ((width >> shift).max(1), (height >> shift).max(1));
            picture("post bloom mip", sz, none)
        });
        let bind = |first: &wgpu::TextureView,
                    second: &wgpu::TextureView,
                    bloom: &wgpu::TextureView,
                    look: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("post bindings"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(first),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(second),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: look.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(bloom),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                ],
            })
        };
        let bloom_prefilter = [
            bind(&scene, &scene, &bloom_views[1], &self.across_look),
            bind(&moved, &moved, &bloom_views[1], &self.across_look),
        ];
        let bloom_down: [wgpu::BindGroup; BLOOM_LEVELS - 1] = std::array::from_fn(|i| {
            bind(
                &bloom_views[i],
                &bloom_views[i],
                &bloom_views[i],
                &self.across_look,
            )
        });
        let bloom_up: [wgpu::BindGroup; BLOOM_LEVELS - 1] = std::array::from_fn(|i| {
            let src = i + 1;
            bind(
                &bloom_views[src],
                &bloom_views[src],
                &bloom_views[src],
                &self.across_look,
            )
        });
        Targets {
            size: (width, height),
            across: [
                bind(&scene, &scene, &bloom_views[0], &self.across_look),
                bind(&moved, &moved, &bloom_views[0], &self.across_look),
            ],
            down: bind(&across_view, &across_view, &bloom_views[0], &self.down_look),
            bloom_prefilter,
            bloom_down,
            bloom_up,
            composite: [
                bind(&scene, &down_view, &bloom_views[0], &self.across_look),
                bind(&moved, &down_view, &bloom_views[0], &self.across_look),
            ],
            scene,
            moved,
            across_view,
            down_view,
            bloom_views,
        }
    }

    /// Draws `source` onto `screen`, blurred by the tilt-shift while it is on, then graded, as
    /// `finish` says.
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        screen: &wgpu::TextureView,
        source: Source,
        finish: &Finish<'_>,
    ) {
        let Some(targets) = &self.targets else {
            return;
        };
        let Finish {
            tilt,
            lens,
            centre,
            figures,
            grade,
            raw,
            patina,
        } = *finish;
        let blur = tilt.enabled || (!raw && lens[0][3] > 0.);
        let figures = &figures[..figures.len().min(MAX_FIGURES)];
        let (width, height) = (targets.size.0 as f32, targets.size.1 as f32);
        let balance = white_balance(grade.temperature, grade.tint);
        let tonemap = match grade.tonemap {
            Tonemap::None => 0.0,
            Tonemap::Aces => 1.0,
            Tonemap::Filmic => 2.0,
        };
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let gamma = grade.gamma.map(|gamma| 1.0 / gamma.max(0.01));
        let numbers = |direction: [f32; 2]| -> [u8; LOOK_BYTES as usize] {
            let mut bytes = [0_u8; LOOK_BYTES as usize];
            let mut offset = 0;
            let mut push = |values: &[f32]| {
                for value in values {
                    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                    offset += 4;
                }
            };
            push(&[
                centre,
                tilt.height.max(0.0) * 0.5,
                tilt.feather,
                if tilt.enabled {
                    tilt.blur_px.max(0.)
                } else {
                    0.
                },
                tilt.angle_deg.to_radians(),
                flag(blur),
                width,
                height,
                direction[0],
                direction[1],
                grade.exposure_ev.exp2(),
                grade.contrast.max(0.0),
                balance[0],
                balance[1],
                balance[2],
                grade.saturation.max(0.0),
                grade.lift[0],
                grade.lift[1],
                grade.lift[2],
                grade.vibrance,
                gamma[0],
                gamma[1],
                gamma[2],
                grade.vignette.clamp(0.0, 1.0),
                grade.gain[0],
                grade.gain[1],
                grade.gain[2],
                tonemap,
                grade.split_shadows[0],
                grade.split_shadows[1],
                grade.split_shadows[2],
                grade.split_balance,
                grade.split_highlights[0],
                grade.split_highlights[1],
                grade.split_highlights[2],
                flag(raw),
                figures.len() as f32,
                FIGURE_FEATHER,
                if raw { 0.0 } else { self.bloom },
                self.bloom_threshold,
            ]);
            for row in patina {
                push(&row);
            }
            push(&[
                self.film_strength,
                flag(self.high_fantasy),
                self.edge_strength,
                0.0,
            ]);
            for row in lens {
                push(&row);
            }
            for found in figures {
                push(&[found.min[0], found.min[1], found.max[0], found.max[1]]);
            }
            bytes
        };
        queue.write_buffer(&self.across_look, 0, &numbers([1.0, 0.0]));
        let which = match source {
            Source::Scene => 0,
            Source::Moved => 1,
        };
        let mut draw_pass = |pipeline: &wgpu::RenderPipeline,
                             bind_group: &wgpu::BindGroup,
                             view: &wgpu::TextureView,
                             load: wgpu::LoadOp<wgpu::Color>| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        if blur {
            queue.write_buffer(&self.down_look, 0, &numbers([0.0, 1.0]));
            draw_pass(
                &self.blur,
                &targets.across[which],
                &targets.across_view,
                clear,
            );
            draw_pass(&self.blur, &targets.down, &targets.down_view, clear);
        }
        if !raw && self.bloom > 1e-4 {
            draw_pass(
                &self.bloom_prefilter,
                &targets.bloom_prefilter[which],
                &targets.bloom_views[0],
                clear,
            );
            for i in 0..(BLOOM_LEVELS - 1) {
                draw_pass(
                    &self.bloom_down,
                    &targets.bloom_down[i],
                    &targets.bloom_views[i + 1],
                    clear,
                );
            }
            for i in (0..(BLOOM_LEVELS - 1)).rev() {
                draw_pass(
                    &self.bloom_up,
                    &targets.bloom_up[i],
                    &targets.bloom_views[i],
                    wgpu::LoadOp::Load,
                );
            }
        }
        draw_pass(&self.composite, &targets.composite[which], screen, clear);
    }
}
