//! The rules grid and the combatant tokens, drawn over the splats: thin lines around each open
//! square and a disc per combatant, coloured by side, with a ring round the one whose turn it is.
//! They are depth tested against the splats' depth (alpha-clipped, without the cutaway's splats),
//! so a wall in front hides them; each vertex is drawn `TOWARD_EYE_M` nearer the camera so the
//! floor's own splats never do.
use wgpu::util::DeviceExt;

use crate::camera::CameraFrame;
use crate::wire::{GridView, Side};

/// Lines and discs sit this far above the floor, in metres.
const GRID_LIFT_M: f32 = 0.03;
const TOKEN_LIFT_M: f32 = 0.05;
/// How far towards the camera each vertex is drawn, in metres: more than the floor scan's
/// thickness, less than anything that should stand in front of a token.
const TOWARD_EYE_M: f32 = 0.25;
/// A token's radius and the active ring's inner and outer radius, as shares of a square.
const TOKEN_RADIUS_SHARE: f32 = 0.36;
const RING_SHARE: (f32, f32) = (0.40, 0.47);
const DISC_SEGMENTS: u32 = 32;
const GRID_COLOUR: [f32; 4] = [1.0, 1.0, 1.0, 0.55];
const HERO_COLOUR: [f32; 4] = [0.25, 0.55, 1.0, 0.92];
const ENEMY_COLOUR: [f32; 4] = [0.95, 0.28, 0.22, 0.92];
const FALLEN_COLOUR: [f32; 4] = [0.45, 0.45, 0.45, 0.85];
const ACTIVE_RING_COLOUR: [f32; 4] = [1.0, 0.95, 0.55, 1.0];

const SHADER: &str = "
struct Camera { view_projection: mat4x4<f32>, eye: vec4f };
@group(0) @binding(0) var<uniform> camera: Camera;
struct VertexOut {
    @builtin(position) position: vec4f,
    @location(0) colour: vec4f,
};
@vertex fn vs_main(@location(0) position: vec3f, @location(1) colour: vec4f) -> VertexOut {
    var out: VertexOut;
    let nearer = position + normalize(camera.eye.xyz - position) * camera.eye.w;
    out.position = camera.view_projection * vec4f(nearer, 1.0);
    out.colour = colour;
    return out;
}
@fragment fn fs_main(input: VertexOut) -> @location(0) vec4f {
    return input.colour;
}
";

/// The camera uniform: the view-projection matrix, then the eye and `TOWARD_EYE_M`.
const CAMERA_BYTES: u64 = 80;

/// A combatant's token as drawn: where its disc is now (metres, on the floor), its side, whether
/// it is down, and whether it is its turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token {
    pub centre: [f32; 3],
    pub side: Side,
    pub fallen: bool,
    pub active: bool,
}

/// One vertex: position then colour, seven floats.
type Vertex = [f32; 7];

/// The overlay's pipelines and its current lines and triangles.
pub struct Overlay {
    lines: wgpu::RenderPipeline,
    triangles: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    line_vertices: Option<(wgpu::Buffer, u32)>,
    triangle_vertices: Option<(wgpu::Buffer, u32)>,
}

impl Overlay {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield overlay camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield overlay bindings"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield overlay bindings"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield overlay shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield overlay pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |topology| {
            let attributes = [
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 12,
                    shader_location: 1,
                },
            ];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("battlefield overlay"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 28,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attributes,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: countersplat_render::DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            lines: pipeline(wgpu::PrimitiveTopology::LineList),
            triangles: pipeline(wgpu::PrimitiveTopology::TriangleList),
            bind_group,
            uniform,
            line_vertices: None,
            triangle_vertices: None,
        }
    }

    /// Replaces the grid lines with `grid`'s open squares.
    pub fn set_grid(&mut self, device: &wgpu::Device, grid: &GridView) {
        let y = grid.origin_m[1] + GRID_LIFT_M;
        let corner = |col: u16, row: u16| {
            [
                grid.origin_m[0] + f32::from(col) * grid.square_m,
                y,
                grid.origin_m[2] + f32::from(row) * grid.square_m,
            ]
        };
        let mut lines: Vec<Vertex> = Vec::new();
        let mut segment = |from: [f32; 3], to: [f32; 3]| {
            lines.push(vertex(from, GRID_COLOUR));
            lines.push(vertex(to, GRID_COLOUR));
        };
        for row in 0..grid.rows {
            for col in 0..grid.cols {
                if !grid.is_open(col, row) {
                    continue;
                }
                // Each open square draws its top and left edges, and its bottom and right edges
                // when the neighbour there is not open (which would draw them itself).
                segment(corner(col, row), corner(col + 1, row));
                segment(corner(col, row), corner(col, row + 1));
                if !grid.is_open(col, row + 1) {
                    segment(corner(col, row + 1), corner(col + 1, row + 1));
                }
                if !grid.is_open(col + 1, row) {
                    segment(corner(col + 1, row), corner(col + 1, row + 1));
                }
            }
        }
        self.line_vertices = upload(device, "battlefield grid", &lines);
    }

    /// Replaces the tokens with `tokens`, on squares `square_m` wide.
    pub fn set_tokens(&mut self, device: &wgpu::Device, square_m: f32, tokens: &[Token]) {
        let mut triangles: Vec<Vertex> = Vec::new();
        for token in tokens {
            let mut centre = token.centre;
            centre[1] += TOKEN_LIFT_M;
            let colour = match (token.fallen, token.side) {
                (true, _) => FALLEN_COLOUR,
                (false, Side::Heroes) => HERO_COLOUR,
                (false, Side::Enemies) => ENEMY_COLOUR,
            };
            annulus(
                &mut triangles,
                centre,
                0.0,
                TOKEN_RADIUS_SHARE * square_m,
                colour,
            );
            if token.active {
                let (inner, outer) = RING_SHARE;
                annulus(
                    &mut triangles,
                    centre,
                    inner * square_m,
                    outer * square_m,
                    ACTIVE_RING_COLOUR,
                );
            }
        }
        self.triangle_vertices = upload(device, "battlefield tokens", &triangles);
    }

    /// Draws the grid and tokens over `color` (loaded, not cleared), tested against the splats'
    /// `depth`.
    pub fn draw(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: &CameraFrame,
    ) {
        let matrix = frame.view_projection();
        let eye = [frame.eye[0], frame.eye[1], frame.eye[2], TOWARD_EYE_M];
        let bytes: Vec<u8> = matrix
            .iter()
            .chain(&eye)
            .flat_map(|value| value.to_le_bytes())
            .collect();
        queue.write_buffer(&self.uniform, 0, &bytes);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("battlefield overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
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
        for (pipeline, vertices) in [
            (&self.lines, &self.line_vertices),
            (&self.triangles, &self.triangle_vertices),
        ] {
            if let Some((buffer, count)) = vertices {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..*count, 0..1);
            }
        }
    }
}

fn vertex(position: [f32; 3], colour: [f32; 4]) -> Vertex {
    [
        position[0],
        position[1],
        position[2],
        colour[0],
        colour[1],
        colour[2],
        colour[3],
    ]
}

/// Triangles of a flat ring from `inner` to `outer` metres round `centre` (a disc when `inner` is
/// zero).
fn annulus(out: &mut Vec<Vertex>, centre: [f32; 3], inner: f32, outer: f32, colour: [f32; 4]) {
    let point = |radius: f32, step: u32| {
        let angle = step as f32 / DISC_SEGMENTS as f32 * std::f32::consts::TAU;
        vertex(
            [
                centre[0] + radius * angle.cos(),
                centre[1],
                centre[2] + radius * angle.sin(),
            ],
            colour,
        )
    };
    for step in 0..DISC_SEGMENTS {
        let (a, b) = (point(outer, step), point(outer, step + 1));
        if inner <= 0.0 {
            out.extend([vertex(centre, colour), a, b]);
        } else {
            let (c, d) = (point(inner, step), point(inner, step + 1));
            out.extend([c, a, b, c, b, d]);
        }
    }
}

fn upload(device: &wgpu::Device, label: &str, vertices: &[Vertex]) -> Option<(wgpu::Buffer, u32)> {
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
    // A battlefield has at most a few thousand vertices.
    Some((buffer, vertices.len() as u32))
}
