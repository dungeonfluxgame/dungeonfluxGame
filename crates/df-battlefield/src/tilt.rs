//! The tilt-shift (miniature) post pass. The splats, grid and figures are drawn into an off-screen
//! picture; two half-resolution passes blur it across then down, each pixel by a radius that grows
//! with its distance from the focus band; the last pass blends the sharp and blurred pictures by
//! that distance onto the screen and applies saturation, contrast and the vignette. Labels are
//! HTML above the canvas, so they stay sharp. The vendored renderer's post-processing is its
//! game's own composition, so the page has its own pass.
use crate::wire::TiltShiftSettings;

const SHADER: &str = "
struct Look {
    centre: f32, half_height: f32, feather: f32, blur_px: f32,
    angle: f32, saturation: f32, contrast: f32, vignette: f32,
    size: vec2f, direction: vec2f,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var blurred: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
@group(0) @binding(3) var<uniform> look: Look;

struct Out { @builtin(position) position: vec4f, @location(0) uv: vec2f };

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Out;
    out.position = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

// 0 inside the focus band, rising to 1 a feather past it.
fn blur_amount(uv: vec2f) -> f32 {
    let aspect = look.size.x / max(look.size.y, 1.0);
    let offset = vec2f((uv.x - 0.5) * aspect, uv.y - look.centre);
    let across = vec2f(-sin(look.angle), cos(look.angle));
    let distance = abs(dot(offset, across));
    return smoothstep(look.half_height, look.half_height + max(look.feather, 0.0001), distance);
}

@fragment fn fs_blur(input: Out) -> @location(0) vec4f {
    let radius_px = look.blur_px * blur_amount(input.uv);
    let step = look.direction * (radius_px / 4.0) / look.size;
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var tap = -4; tap <= 4; tap++) {
        let weight = exp(-f32(tap * tap) / 8.0);
        sum += textureSampleLevel(source, smooth_sampler, input.uv + step * f32(tap), 0.0) * weight;
        total += weight;
    }
    return sum / total;
}

@fragment fn fs_composite(input: Out) -> @location(0) vec4f {
    let sharp = textureSampleLevel(source, smooth_sampler, input.uv, 0.0).rgb;
    let soft = textureSampleLevel(blurred, smooth_sampler, input.uv, 0.0).rgb;
    var colour = mix(sharp, soft, clamp(blur_amount(input.uv) * 3.0, 0.0, 1.0));
    let luma = dot(colour, vec3f(0.2126, 0.7152, 0.0722));
    colour = max(mix(vec3f(luma), colour, look.saturation), vec3f(0.0));
    colour = max((colour - vec3f(0.18)) * look.contrast + vec3f(0.18), vec3f(0.0));
    let aspect = look.size.x / max(look.size.y, 1.0);
    let corner = length((input.uv - vec2f(0.5)) * vec2f(aspect, 1.0));
    colour *= 1.0 - look.vignette * smoothstep(0.35, 1.0, corner);
    return vec4f(colour, 1.0);
}
";

/// The look uniform: eight numbers, the full size and the blur direction (48 bytes).
const LOOK_BYTES: u64 = 48;
/// The blurred pictures' format: room for bright splats without banding.
const BLUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The pass's pictures at one size.
struct Targets {
    size: (u32, u32),
    scene: wgpu::TextureView,
    across: wgpu::BindGroup,
    down: wgpu::BindGroup,
    composite: wgpu::BindGroup,
    across_view: wgpu::TextureView,
    down_view: wgpu::TextureView,
}

/// The tilt-shift pass.
pub struct TiltShift {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    across_look: wgpu::Buffer,
    down_look: wgpu::Buffer,
    targets: Option<Targets>,
}

impl TiltShift {
    /// The pass for a screen in `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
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
            label: Some("tilt-shift bindings"),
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
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tilt-shift shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tilt-shift pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, target: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tilt-shift"),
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
                        blend: None,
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
        let look_buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tilt-shift look"),
                size: LOOK_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            format,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("tilt-shift sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            blur: pipeline("fs_blur", BLUR_FORMAT),
            composite: pipeline("fs_composite", format),
            layout,
            across_look: look_buffer(),
            down_look: look_buffer(),
            targets: None,
        }
    }

    /// The off-screen picture the scene is drawn into this frame, `width` by `height` (made again
    /// when the size changed).
    pub fn scene_target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> wgpu::TextureView {
        let targets = match self.targets.take() {
            Some(targets) if targets.size == (width, height) => targets,
            _ => self.make_targets(device, width, height),
        };
        let scene = targets.scene.clone();
        self.targets = Some(targets);
        scene
    }

    fn make_targets(&self, device: &wgpu::Device, width: u32, height: u32) -> Targets {
        let picture = |label, size: (u32, u32), format| {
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
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let half = ((width / 2).max(1), (height / 2).max(1));
        let scene = picture("tilt-shift scene", (width, height), self.format);
        let across_view = picture("tilt-shift across", half, BLUR_FORMAT);
        let down_view = picture("tilt-shift down", half, BLUR_FORMAT);
        let bind = |first: &wgpu::TextureView, second: &wgpu::TextureView, look: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tilt-shift bindings"),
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
                ],
            })
        };
        Targets {
            size: (width, height),
            across: bind(&scene, &scene, &self.across_look),
            down: bind(&across_view, &across_view, &self.down_look),
            composite: bind(&scene, &down_view, &self.across_look),
            scene,
            across_view,
            down_view,
        }
    }

    /// Blurs the scene drawn into `scene_target` by `look` (its band centred at `centre`, a share
    /// of the screen height from the top) and draws it onto `screen`.
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        screen: &wgpu::TextureView,
        look: &TiltShiftSettings,
        centre: f32,
    ) {
        let Some(targets) = &self.targets else {
            return;
        };
        let (width, height) = (targets.size.0 as f32, targets.size.1 as f32);
        let numbers = |direction: [f32; 2]| -> Vec<u8> {
            [
                centre,
                look.height.max(0.0) * 0.5,
                look.feather,
                look.blur_px.max(0.0),
                look.angle_deg.to_radians(),
                look.saturation,
                look.contrast,
                look.vignette,
                width,
                height,
                direction[0],
                direction[1],
            ]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
        };
        queue.write_buffer(&self.across_look, 0, &numbers([1.0, 0.0]));
        queue.write_buffer(&self.down_look, 0, &numbers([0.0, 1.0]));
        for (pipeline, bind_group, view) in [
            (&self.blur, &targets.across, &targets.across_view),
            (&self.blur, &targets.down, &targets.down_view),
            (&self.composite, &targets.composite, screen),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tilt-shift"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
        }
    }
}
