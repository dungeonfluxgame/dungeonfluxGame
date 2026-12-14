//! The camera motion blur, after McGuire et al., "A Reconstruction Filter for Plausible Motion
//! Blur" (2012). A full-screen pass writes each pixel's motion since the last frame to the
//! velocity buffer by reprojecting its depth with the last frame's view-projection (the camera's
//! motion), with its distance from the eye; the figures then write their own (`overlay`). Each
//! pixel's blur is its motion times the shutter's exposure share (`shutter`), centred on the
//! frame and at most `TILE_PX` either side. Two small passes keep the widest blur in each tile
//! and then in its neighbourhood, so a fast edge blurs over a still background; the last pass
//! samples along that widest blur with per-pixel jitter and weighs each sample by depth and by
//! whose blur reaches whom, so a moving figure smears without haloing the floor behind it. The
//! grid, marks and effects are drawn after this pass, and the HUD is HTML, so neither blurs.
use countersplat_render::camera::{self, Mat4};

use crate::camera::CameraFrame;
use crate::post::SCENE_FORMAT;

/// The velocity buffer's format: pixels moved since the last frame (x right, y down), then the
/// distance from the eye's plane in metres. W marks rigid model pixels.
pub const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The tiles' side in pixels, which is also the blur's longest reach either side of a pixel.
const TILE_PX: u32 = 24;

const SHADER: &str = "
struct Shutter {
    // this frame's view-projection, inverted
    inverse_now: mat4x4f,
    // the last frame's view-projection
    previous: mat4x4f,
    // width, height, exposure share, samples
    frame: vec4f,
    // near, far, longest reach in pixels (the tile side), velocity view
    depth: vec4f,
};
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var velocity: texture_2d<f32>;
@group(0) @binding(2) var tiles: texture_2d<f32>;
@group(0) @binding(3) var scene: texture_2d<f32>;
@group(0) @binding(4) var<uniform> shutter: Shutter;

struct Out { @builtin(position) position: vec4f };

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Out;
    out.position = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    return out;
}

fn last_pixel() -> vec2i {
    return vec2i(shutter.frame.xy) - 1;
}

// Half the blur of a pixel that moved `moved` pixels: the shutter's share of it, centred on the
// frame, at most the longest reach.
fn spread(moved: vec2f) -> vec2f {
    let half = moved * shutter.frame.z * 0.5;
    let reach = length(half);
    if reach > shutter.depth.z {
        return half * (shutter.depth.z / reach);
    }
    return half;
}

// The distance from the eye's plane, in metres, of the depth at `pixel`.
fn view_depth(pixel: vec2i) -> f32 {
    let stored = textureLoad(depth, pixel, 0);
    let near = shutter.depth.x;
    let far = shutter.depth.y;
    return near * far / (far - stored * (far - near));
}

// Jorge Jimenez's interleaved gradient noise, 0 to 1.
fn noise(pixel: vec2f) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
}

@fragment fn fs_velocity(input: Out) -> @location(0) vec4f {
    let pixel = vec2i(input.position.xy);
    let stored = textureLoad(depth, pixel, 0);
    let uv = input.position.xy / shutter.frame.xy;
    let world = shutter.inverse_now * vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, stored, 1.0);
    let before = shutter.previous * vec4f(world.xyz / world.w, 1.0);
    if before.w <= 1e-4 {
        return vec4f(0.0, 0.0, view_depth(pixel), 0.0);
    }
    let before_uv = vec2f(before.x / before.w * 0.5 + 0.5, 0.5 - before.y / before.w * 0.5);
    return vec4f((uv - before_uv) * shutter.frame.xy, view_depth(pixel), 0.0);
}

@fragment fn fs_tile_max(input: Out) -> @location(0) vec4f {
    let side = i32(shutter.depth.z);
    let origin = vec2i(input.position.xy) * side;
    var widest = vec2f(0.0);
    var widest_squared = 0.0;
    for (var y = 0; y < side; y++) {
        for (var x = 0; x < side; x++) {
            let pixel = min(origin + vec2i(x, y), last_pixel());
            let half = spread(textureLoad(velocity, pixel, 0).xy);
            let squared = dot(half, half);
            if squared > widest_squared {
                widest = half;
                widest_squared = squared;
            }
        }
    }
    return vec4f(widest, 0.0, 0.0);
}

@fragment fn fs_neighbour_max(input: Out) -> @location(0) vec4f {
    let tile = vec2i(input.position.xy);
    let last_tile = vec2i(textureDimensions(tiles)) - 1;
    var widest = vec2f(0.0);
    var widest_squared = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let half = textureLoad(tiles, clamp(tile + vec2i(x, y), vec2i(0), last_tile), 0).xy;
            let squared = dot(half, half);
            if squared > widest_squared {
                widest = half;
                widest_squared = squared;
            }
        }
    }
    return vec4f(widest, 0.0, 0.0);
}

// How far in front a depth may be and still count as level with another, in metres.
const LEVEL_M = 0.25;

// 1 when `near_z` is not behind `far_z`, fading to 0 over `LEVEL_M`.
fn in_front(near_z: f32, far_z: f32) -> f32 {
    return clamp(1.0 - (near_z - far_z) / LEVEL_M, 0.0, 1.0);
}

fn cone(distance: f32, reach: f32) -> f32 {
    return clamp(1.0 - distance / reach, 0.0, 1.0);
}

fn cylinder(distance: f32, reach: f32) -> f32 {
    return 1.0 - smoothstep(0.95 * reach, 1.05 * reach, distance);
}

@fragment fn fs_reconstruct(input: Out) -> @location(0) vec4f {
    let pixel = vec2i(input.position.xy);
    let here = textureLoad(scene, pixel, 0);
    if shutter.depth.w > 0.5 {
        // The velocity view: grey is still, red rightward, green upward, full at twice the reach.
        let moved = textureLoad(velocity, pixel, 0).xy / (2.0 * shutter.depth.z);
        let shown = clamp(moved, vec2f(-1.0), vec2f(1.0));
        return vec4f(0.5 + 0.5 * shown.x, 0.5 - 0.5 * shown.y, 0.5, 1.0);
    }
    let last_tile = vec2i(textureDimensions(tiles)) - 1;
    let widest = textureLoad(tiles, min(pixel / i32(shutter.depth.z), last_tile), 0).xy;
    if length(widest) < 0.5 {
        return here;
    }
    let moved_here = textureLoad(velocity, pixel, 0);
    let local = spread(moved_here.xy);
    let reach_here = max(length(local), 0.5);
    // The widest neighbour can be a prop moving across an almost still
    // forearm. Sample the surface along its own velocity wherever reliable.
    let search = select(widest, local, reach_here > 1.35);
    let z_here = moved_here.z;
    let samples = i32(shutter.frame.w);
    let middle = (samples - 1) / 2;
    let jitter = noise(input.position.xy) - 0.5;
    var weight = 1.0 / reach_here;
    var sum = here * weight;
    for (var index = 0; index < samples; index++) {
        if index == middle {
            continue;
        }
        let along = mix(-1.0, 1.0, (f32(index) + jitter + 1.0) / f32(samples + 1));
        let offset = search * along;
        let there = clamp(vec2i(floor(input.position.xy + offset)), vec2i(0), last_pixel());
        let distance = length(offset);
        let moved_there = textureLoad(velocity, there, 0);
        let remote = spread(moved_there.xy);
        let reach_there = max(length(remote), 0.5);
        let lateral = abs(offset.x*remote.y - offset.y*remote.x) / reach_there;
        let crosses = 1.0 - smoothstep(0.75,1.65+0.12*distance,lateral);
        let z_there = moved_there.z;
        // A sample in front whose own blur reaches here, the background behind this pixel's
        // blur, and both blurred together.
        let share = in_front(z_there, z_here) * cone(distance, reach_there) * crosses
            + in_front(z_here, z_there) * cone(distance, reach_here)
            + cylinder(distance, reach_there) * cylinder(distance, reach_here) * 2.0 * crosses
                * in_front(max(z_here,z_there),min(z_here,z_there));
        weight += share;
        sum += share * textureLoad(scene, there, 0);
    }
    // A thin handle can travel several times its width between samples.
    // Retain a short exposure of the current surface over the long one.
    // The trail can still reach neighbouring pixels at the full velocity.
    let rigid = select(0.0, 0.62 * smoothstep(1.0, 4.0, reach_here), moved_here.w > 0.5);
    return mix(sum / weight, here, rigid);
}
";

/// The uniform: two matrices and two `vec4f`s (160 bytes).
const SHUTTER_BYTES: u64 = 160;

/// The pass's pictures and bindings at one size.
struct Targets {
    size: (u32, u32),
    velocity: wgpu::TextureView,
    tiles: wgpu::TextureView,
    neighbours: wgpu::TextureView,
    /// Each pass's bindings: none of them binds the picture its pass draws into.
    velocity_bindings: wgpu::BindGroup,
    tile_bindings: wgpu::BindGroup,
    neighbour_bindings: wgpu::BindGroup,
}

/// This frame's motion blur.
pub struct Exposure<'a> {
    /// This frame's camera and the last frame's view-projection.
    pub frame: &'a CameraFrame,
    pub previous: &'a Mat4,
    /// The share of one frame's motion the blur spans (`ShutterSettings::exposure_share`).
    pub share: f32,
    pub samples: u32,
    /// Shows the velocity buffer instead of the picture.
    pub show_velocity: bool,
}

/// The motion-blur pass.
pub struct MotionBlur {
    layout: wgpu::BindGroupLayout,
    velocity: wgpu::RenderPipeline,
    tile_max: wgpu::RenderPipeline,
    neighbour_max: wgpu::RenderPipeline,
    reconstruct: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    targets: Option<Targets>,
}

impl MotionBlur {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture_entry = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("motion blur bindings"),
            entries: &[
                texture_entry(0, wgpu::TextureSampleType::Depth),
                texture_entry(1, float),
                texture_entry(2, float),
                texture_entry(3, float),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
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
            label: Some("motion blur shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("motion blur pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("motion blur"),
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
                        format,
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
        Self {
            velocity: pipeline("fs_velocity", VELOCITY_FORMAT),
            tile_max: pipeline("fs_tile_max", VELOCITY_FORMAT),
            neighbour_max: pipeline("fs_neighbour_max", VELOCITY_FORMAT),
            reconstruct: pipeline("fs_reconstruct", SCENE_FORMAT),
            layout,
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("motion blur shutter"),
                size: SHUTTER_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            targets: None,
        }
    }

    /// The velocity buffer for a view `width` by `height`, whose depth is `depth` and whose scene
    /// is drawn into `scene` (all made again when the size changed).
    pub fn velocity_target(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        depth: &wgpu::TextureView,
        scene: &wgpu::TextureView,
    ) -> wgpu::TextureView {
        let targets = match self.targets.take() {
            Some(targets) if targets.size == size => targets,
            _ => self.make_targets(device, size, depth, scene),
        };
        let velocity = targets.velocity.clone();
        self.targets = Some(targets);
        velocity
    }

    fn make_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        depth: &wgpu::TextureView,
        scene: &wgpu::TextureView,
    ) -> Targets {
        let picture = |label, size: (u32, u32)| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0.max(1),
                        height: size.1.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: VELOCITY_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let tiled = (size.0.div_ceil(TILE_PX), size.1.div_ceil(TILE_PX));
        let velocity = picture("motion blur velocity", size);
        let tiles = picture("motion blur tile max", tiled);
        let neighbours = picture("motion blur neighbour max", tiled);
        let bind = |second: &wgpu::TextureView, third: &wgpu::TextureView| {
            let view = wgpu::BindingResource::TextureView;
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("motion blur bindings"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: view(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: view(second),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: view(third),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: view(scene),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: self.uniform.as_entire_binding(),
                    },
                ],
            })
        };
        Targets {
            size,
            // The velocity pass reads neither: it binds the tile pictures in their places.
            velocity_bindings: bind(&tiles, &neighbours),
            // The tile pass and the reconstruction read the velocity and the neighbourhoods.
            tile_bindings: bind(&velocity, &neighbours),
            neighbour_bindings: bind(&velocity, &tiles),
            velocity,
            tiles,
            neighbours,
        }
    }

    /// Writes the camera's motion since the last frame into the velocity buffer, for
    /// `exposure`. False when this frame's camera cannot be inverted (then nothing is written).
    pub fn write_velocity(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        exposure: &Exposure<'_>,
    ) -> bool {
        self.write_scene_velocity(queue, encoder, false, exposure)
    }

    pub fn write_scene_velocity(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        static_tabletop: bool,
        exposure: &Exposure<'_>,
    ) -> bool {
        let (Some(targets), Some(inverse)) = (
            &self.targets,
            camera::inverse(&exposure.frame.view_projection()),
        ) else {
            return false;
        };
        let frame = exposure.frame;
        let numbers = [
            frame.width as f32,
            frame.height as f32,
            exposure.share,
            exposure.samples as f32,
            frame.near,
            frame.far,
            TILE_PX as f32,
            if exposure.show_velocity { 1.0 } else { 0.0 },
        ];
        let mut bytes = [0_u8; SHUTTER_BYTES as usize];
        for (index, value) in inverse
            .iter()
            .chain(exposure.previous)
            .chain(&numbers)
            .enumerate()
        {
            let at = index * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.uniform, 0, &bytes);
        if static_tabletop {
            // A fixed tabletop's backdrop is behind every moving model and
            // has zero motion. Actors overwrite these neutral velocities.
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("static tabletop velocity"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.velocity,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.,
                            g: 0.,
                            b: f64::from(frame.far),
                            a: 0.,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return true;
        }
        full_screen(
            encoder,
            &targets.velocity,
            &self.velocity,
            &targets.velocity_bindings,
        );
        true
    }

    /// Blurs the scene by the velocity buffer into `moved`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, moved: &wgpu::TextureView) {
        let Some(targets) = &self.targets else {
            return;
        };
        full_screen(
            encoder,
            &targets.tiles,
            &self.tile_max,
            &targets.tile_bindings,
        );
        full_screen(
            encoder,
            &targets.neighbours,
            &self.neighbour_max,
            &targets.neighbour_bindings,
        );
        full_screen(encoder, moved, &self.reconstruct, &targets.tile_bindings);
    }
}

/// One full-screen pass of `pipeline` into `view`.
fn full_screen(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bindings: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("motion blur"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bindings, &[]);
    pass.draw(0..3, 0..1);
}
