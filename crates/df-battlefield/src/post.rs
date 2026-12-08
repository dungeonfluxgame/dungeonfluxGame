//! The post pass: the scene (splats, figures, effects) is drawn into a linear half-float picture,
//! optionally blurred by the motion blur (`motion_blur`) into a second one, and this pass draws it
//! onto the screen in one full-screen composite: the tilt-shift (two half-resolution passes blur
//! the picture across then down, each pixel by a radius that grows with its distance from the
//! focus band, only while the tilt-shift is on; the composite blends sharp and blurred by that
//! distance), then the colour grade (`grade`, `wire::GradeSettings`) in linear light: exposure,
//! white balance in LMS cone space, contrast round 18% grey, the tonemap, lift/gamma/gain,
//! saturation and vibrance, the split tone and the vignette, dithered in sRGB steps so gradients
//! do not band. The screen's sRGB view encodes the result. Labels are HTML above the canvas, so
//! they stay sharp. The vendored renderer's post-processing is its game's own composition, so the
//! page has its own pass.
use crate::grade::white_balance;
use crate::wire::{GradeSettings, TiltShiftSettings, Tonemap};

/// The scene pictures' format: linear light with room above white for the tonemap.
pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const SHADER: &str = "
struct Look {
    // centre, half height, feather, blur pixels
    tilt: vec4f,
    // angle, on, width, height
    tilt_more: vec4f,
    // blur direction, exposure scale, contrast
    direction: vec4f,
    // white balance gains (LMS), saturation
    balance: vec4f,
    // lift, vibrance
    lift: vec4f,
    // 1 / gamma, vignette
    gamma: vec4f,
    // gain, tonemap (0 none, 1 ACES, 2 filmic)
    gain: vec4f,
    // split-tone shadows, split balance
    shadows: vec4f,
    // split-tone highlights, raw (1: no grade, for the velocity view)
    highlights: vec4f,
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

fn size() -> vec2f {
    return look.tilt_more.zw;
}

// 0 inside the focus band, rising to 1 a feather past it.
fn blur_amount(uv: vec2f) -> f32 {
    let aspect = size().x / max(size().y, 1.0);
    let offset = vec2f((uv.x - 0.5) * aspect, uv.y - look.tilt.x);
    let angle = look.tilt_more.x;
    let across = vec2f(-sin(angle), cos(angle));
    let distance = abs(dot(offset, across));
    return smoothstep(look.tilt.y, look.tilt.y + max(look.tilt.z, 0.0001), distance);
}

@fragment fn fs_blur(input: Out) -> @location(0) vec4f {
    let radius_px = look.tilt.w * blur_amount(input.uv);
    let step = look.direction.xy * (radius_px / 4.0) / size();
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var tap = -4; tap <= 4; tap++) {
        let weight = exp(-f32(tap * tap) / 8.0);
        sum += textureSampleLevel(source, smooth_sampler, input.uv + step * f32(tap), 0.0) * weight;
        total += weight;
    }
    return sum / total;
}

// Linear sRGB to LMS cone space and back (CAT02-based, as Unity's post-processing).
const LINEAR_TO_LMS = mat3x3f(
    vec3f(3.90405e-1, 7.08416e-2, 2.31082e-2),
    vec3f(5.49941e-1, 9.63172e-1, 1.28021e-1),
    vec3f(8.92632e-3, 1.35775e-3, 9.36245e-1));
const LMS_TO_LINEAR = mat3x3f(
    vec3f(2.85847, -2.10182e-1, -4.18120e-2),
    vec3f(-1.62879, 1.15820, -1.18169e-1),
    vec3f(-2.48910e-2, 3.24281e-4, 1.06867));
// Stephen Hill's fit of the ACES reference and output transforms, for linear sRGB.
const ACES_IN = mat3x3f(
    vec3f(0.59719, 0.07600, 0.02840),
    vec3f(0.35458, 0.90834, 0.13383),
    vec3f(0.04823, 0.01566, 0.83777));
const ACES_OUT = mat3x3f(
    vec3f(1.60475, -0.10208, -0.00327),
    vec3f(-0.53108, 1.10813, -0.07276),
    vec3f(-0.07367, -0.00605, 1.07602));
const LUMA = vec3f(0.2126, 0.7152, 0.0722);
const GREY = 0.18;
// Each curve's input scale that keeps 18% grey near 18% grey, so a curve change keeps exposure.
const ACES_SCALE = 1.45;
const FILMIC_SCALE = 3.0;
const FILMIC_WHITE = 11.2;

fn aces(colour: vec3f) -> vec3f {
    let v = ACES_IN * (colour * ACES_SCALE);
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return ACES_OUT * (a / b);
}

// John Hable's filmic curve (Uncharted 2).
fn hable(x: vec3f) -> vec3f {
    let a = 0.15; let b = 0.50; let c = 0.10; let d = 0.20; let e = 0.02; let f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

fn filmic(colour: vec3f) -> vec3f {
    return hable(colour * FILMIC_SCALE) / hable(vec3f(FILMIC_WHITE));
}

fn srgb_encode(c: vec3f) -> vec3f {
    return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
}

fn srgb_decode(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

// Jorge Jimenez's interleaved gradient noise, 0 to 1.
fn noise(pixel: vec2f) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
}

fn grade(input: vec3f, uv: vec2f) -> vec3f {
    var colour = max(input, vec3f(0.0)) * look.direction.z;
    colour = LMS_TO_LINEAR * ((LINEAR_TO_LMS * colour) * look.balance.xyz);
    colour = GREY * pow(max(colour, vec3f(0.0)) / GREY + 1e-6, vec3f(look.direction.w));
    let curve = u32(look.gain.w + 0.5);
    if curve == 1u {
        colour = aces(colour);
    } else if curve == 2u {
        colour = filmic(colour);
    }
    colour = clamp(colour, vec3f(0.0), vec3f(1.0));
    colour = look.gain.xyz * colour + look.lift.xyz * (1.0 - colour);
    colour = pow(max(colour, vec3f(0.0)), look.gamma.xyz);
    var luma = dot(colour, LUMA);
    colour = mix(vec3f(luma), colour, look.balance.w);
    let spread = max(colour.r, max(colour.g, colour.b)) - min(colour.r, min(colour.g, colour.b));
    colour = mix(vec3f(luma), colour, 1.0 + look.lift.w * (1.0 - clamp(spread, 0.0, 1.0)));
    luma = dot(max(colour, vec3f(0.0)), LUMA);
    let toward_highlights = smoothstep(0.0, 1.0, clamp(sqrt(luma) + look.shadows.w, 0.0, 1.0));
    colour *= mix(look.shadows.xyz, look.highlights.xyz, toward_highlights);
    let aspect = size().x / max(size().y, 1.0);
    let corner = length((uv - vec2f(0.5)) * vec2f(aspect, 1.0));
    colour *= 1.0 - look.gamma.w * smoothstep(0.35, 1.0, corner);
    return clamp(colour, vec3f(0.0), vec3f(1.0));
}

@fragment fn fs_composite(input: Out) -> @location(0) vec4f {
    var colour = textureSampleLevel(source, smooth_sampler, input.uv, 0.0).rgb;
    if look.tilt_more.y > 0.5 {
        let soft = textureSampleLevel(blurred, smooth_sampler, input.uv, 0.0).rgb;
        colour = mix(colour, soft, clamp(blur_amount(input.uv) * 3.0, 0.0, 1.0));
    }
    if look.highlights.w > 0.5 {
        return vec4f(colour, 1.0);
    }
    colour = grade(colour, input.uv);
    // Half an 8-bit sRGB step of noise, so the screen's encoding does not band.
    let dither = (noise(input.position.xy) - 0.5) / 255.0;
    colour = srgb_decode(clamp(srgb_encode(colour) + dither, vec3f(0.0), vec3f(1.0)));
    return vec4f(colour, 1.0);
}
";

/// The look uniform: nine `vec4f`s (144 bytes).
const LOOK_BYTES: u64 = 144;

/// Which scene picture the composite shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The scene as drawn.
    Scene,
    /// The scene after the motion blur.
    Moved,
}

/// What the composite does this frame.
pub struct Finish<'a> {
    /// The tilt-shift, its band centred at `centre` (a share of the screen height from the top).
    pub tilt: &'a TiltShiftSettings,
    pub centre: f32,
    pub grade: &'a GradeSettings,
    /// Shows the picture without the grade (the velocity view).
    pub raw: bool,
}

/// The scene pictures for this frame.
pub struct Pictures {
    pub scene: wgpu::TextureView,
    pub moved: wgpu::TextureView,
}

/// The pass's pictures at one size.
struct Targets {
    size: (u32, u32),
    scene: wgpu::TextureView,
    moved: wgpu::TextureView,
    across_view: wgpu::TextureView,
    down_view: wgpu::TextureView,
    /// The across blur and composite bindings, from the scene and from the moved scene.
    across: [wgpu::BindGroup; 2],
    down: wgpu::BindGroup,
    composite: [wgpu::BindGroup; 2],
}

/// The post pass.
pub struct PostPass {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    blur: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    across_look: wgpu::Buffer,
    down_look: wgpu::Buffer,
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
        let pipeline = |entry: &str, target: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("post"),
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
            blur: pipeline("fs_blur", SCENE_FORMAT),
            composite: pipeline("fs_composite", screen_format),
            layout,
            across_look: look_buffer(),
            down_look: look_buffer(),
            targets: None,
        }
    }

    /// The pictures the scene is drawn into this frame, `width` by `height` (made again when the
    /// size changed).
    pub fn pictures(&mut self, device: &wgpu::Device, width: u32, height: u32) -> Pictures {
        let targets = match self.targets.take() {
            Some(targets) if targets.size == (width, height) => targets,
            _ => self.make_targets(device, width, height),
        };
        let pictures = Pictures {
            scene: targets.scene.clone(),
            moved: targets.moved.clone(),
        };
        self.targets = Some(targets);
        pictures
    }

    fn make_targets(&self, device: &wgpu::Device, width: u32, height: u32) -> Targets {
        let picture = |label, size: (u32, u32)| {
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
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let half = ((width / 2).max(1), (height / 2).max(1));
        let scene = picture("post scene", (width, height));
        let moved = picture("post moved scene", (width, height));
        let across_view = picture("post tilt across", half);
        let down_view = picture("post tilt down", half);
        let bind = |first: &wgpu::TextureView, second: &wgpu::TextureView, look: &wgpu::Buffer| {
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
                ],
            })
        };
        Targets {
            size: (width, height),
            across: [
                bind(&scene, &scene, &self.across_look),
                bind(&moved, &moved, &self.across_look),
            ],
            down: bind(&across_view, &across_view, &self.down_look),
            composite: [
                bind(&scene, &down_view, &self.across_look),
                bind(&moved, &down_view, &self.across_look),
            ],
            scene,
            moved,
            across_view,
            down_view,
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
            centre,
            grade,
            raw,
        } = *finish;
        let (width, height) = (targets.size.0 as f32, targets.size.1 as f32);
        let balance = white_balance(grade.temperature, grade.tint);
        let tonemap = match grade.tonemap {
            Tonemap::None => 0.0,
            Tonemap::Aces => 1.0,
            Tonemap::Filmic => 2.0,
        };
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        let gamma = grade.gamma.map(|gamma| 1.0 / gamma.max(0.01));
        let numbers = |direction: [f32; 2]| -> Vec<u8> {
            [
                [
                    centre,
                    tilt.height.max(0.0) * 0.5,
                    tilt.feather,
                    tilt.blur_px.max(0.0),
                ],
                [
                    tilt.angle_deg.to_radians(),
                    flag(tilt.enabled),
                    width,
                    height,
                ],
                [
                    direction[0],
                    direction[1],
                    grade.exposure_ev.exp2(),
                    grade.contrast.max(0.0),
                ],
                [
                    balance[0],
                    balance[1],
                    balance[2],
                    grade.saturation.max(0.0),
                ],
                [grade.lift[0], grade.lift[1], grade.lift[2], grade.vibrance],
                [gamma[0], gamma[1], gamma[2], grade.vignette.clamp(0.0, 1.0)],
                [grade.gain[0], grade.gain[1], grade.gain[2], tonemap],
                [
                    grade.split_shadows[0],
                    grade.split_shadows[1],
                    grade.split_shadows[2],
                    grade.split_balance,
                ],
                [
                    grade.split_highlights[0],
                    grade.split_highlights[1],
                    grade.split_highlights[2],
                    flag(raw),
                ],
            ]
            .iter()
            .flatten()
            .flat_map(|value| value.to_le_bytes())
            .collect()
        };
        queue.write_buffer(&self.across_look, 0, &numbers([1.0, 0.0]));
        let which = match source {
            Source::Scene => 0,
            Source::Moved => 1,
        };
        let mut passes = Vec::with_capacity(3);
        if tilt.enabled {
            queue.write_buffer(&self.down_look, 0, &numbers([0.0, 1.0]));
            passes.push((&self.blur, &targets.across[which], &targets.across_view));
            passes.push((&self.blur, &targets.down, &targets.down_view));
        }
        passes.push((&self.composite, &targets.composite[which], screen));
        for (pipeline, bind_group, view) in passes {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("post"),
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
