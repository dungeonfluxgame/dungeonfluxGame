//! The rules grid and the combatant tokens, drawn over the splats: thin lines around each open
//! square at its own floor height, the height marks (dark ticks across the walls between squares,
//! amber climb edges and red drop edges, shown or hidden together), and a disc per combatant,
//! coloured by side, with a ring round the one whose turn it is.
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
const WALL_COLOUR: [f32; 4] = [0.04, 0.04, 0.06, 0.95];
const CLIMB_COLOUR: [f32; 4] = [1.0, 0.68, 0.1, 0.95];
const DROP_COLOUR: [f32; 4] = [1.0, 0.16, 0.12, 0.95];
/// A wall tick's length as a share of a square, and its width in metres.
const WALL_TICK_SHARE: f32 = 0.5;
const WALL_TICK_WIDTH_M: f32 = 0.1;
/// A climb or drop edge's width in metres.
const EDGE_WIDTH_M: f32 = 0.08;
/// Floors closer than this are one step; up to `CLIMB_M` apart the higher edge is a climb, and
/// beyond it a drop. Display only: what a height change costs is the rules' (`data/movement.lua`).
const STEP_M: f32 = 0.3;
const CLIMB_M: f32 = 1.5;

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
    mark_vertices: Option<(wgpu::Buffer, u32)>,
    triangle_vertices: Option<(wgpu::Buffer, u32)>,
    marks_shown: bool,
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
            mark_vertices: None,
            triangle_vertices: None,
            marks_shown: true,
        }
    }

    /// Whether the height marks are drawn.
    pub fn marks_shown(&self) -> bool {
        self.marks_shown
    }

    pub fn show_marks(&mut self, shown: bool) {
        self.marks_shown = shown;
    }

    /// Replaces the grid lines and height marks with `grid`'s.
    pub fn set_grid(&mut self, device: &wgpu::Device, grid: &GridView) {
        let corner = |col: u16, row: u16, floor: f32| {
            [
                grid.origin_m[0] + f32::from(col) * grid.square_m,
                floor + GRID_LIFT_M,
                grid.origin_m[2] + f32::from(row) * grid.square_m,
            ]
        };
        let mut lines: Vec<Vertex> = Vec::new();
        let mut marks: Vec<Vertex> = Vec::new();
        for row in 0..grid.rows {
            for col in 0..grid.cols {
                let Some(floor) = grid.height_m(col, row) else {
                    continue;
                };
                // Each open square outlines itself at its own height.
                let square = [
                    corner(col, row, floor),
                    corner(col + 1, row, floor),
                    corner(col + 1, row + 1, floor),
                    corner(col, row + 1, floor),
                ];
                for side in 0..4 {
                    lines.push(vertex(square[side], GRID_COLOUR));
                    lines.push(vertex(square[(side + 1) % 4], GRID_COLOUR));
                }
                // The edge toward the east and south neighbours, marked on the higher floor.
                for (next, edge) in [((col + 1, row), (1, 2)), ((col, row + 1), (2, 3))] {
                    let Some(there) = grid.height_m(next.0, next.1) else {
                        continue;
                    };
                    let rise = (there - floor).abs();
                    if rise <= STEP_M {
                        continue;
                    }
                    let colour = if rise <= CLIMB_M {
                        CLIMB_COLOUR
                    } else {
                        DROP_COLOUR
                    };
                    let mut from = square[edge.0];
                    let mut to = square[edge.1];
                    from[1] = floor.max(there) + GRID_LIFT_M;
                    to[1] = from[1];
                    strip(&mut marks, from, to, EDGE_WIDTH_M, colour);
                }
            }
        }
        for &[col, row, to_col, to_row] in &grid.walls {
            let (from, to) = (
                grid.square_centre_m(col, row),
                grid.square_centre_m(to_col, to_row),
            );
            let middle = [
                (from[0] + to[0]) * 0.5,
                from[1].max(to[1]) + GRID_LIFT_M,
                (from[2] + to[2]) * 0.5,
            ];
            // Across the line between the centres.
            let (along_x, along_z) = (to[0] - from[0], to[2] - from[2]);
            let length = along_x.hypot(along_z).max(f32::EPSILON);
            let half = WALL_TICK_SHARE * grid.square_m * 0.5;
            let across = [-along_z / length * half, along_x / length * half];
            strip(
                &mut marks,
                [middle[0] - across[0], middle[1], middle[2] - across[1]],
                [middle[0] + across[0], middle[1], middle[2] + across[1]],
                WALL_TICK_WIDTH_M,
                WALL_COLOUR,
            );
        }
        self.line_vertices = upload(device, "battlefield grid", &lines);
        self.mark_vertices = upload(device, "battlefield height marks", &marks);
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
        let marks = if self.marks_shown {
            &self.mark_vertices
        } else {
            &None
        };
        for (pipeline, vertices) in [
            (&self.lines, &self.line_vertices),
            (&self.triangles, marks),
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

/// Triangles of a flat band `width` metres wide from `from` to `to` (level points).
fn strip(out: &mut Vec<Vertex>, from: [f32; 3], to: [f32; 3], width: f32, colour: [f32; 4]) {
    let (along_x, along_z) = (to[0] - from[0], to[2] - from[2]);
    let length = along_x.hypot(along_z).max(f32::EPSILON);
    let (side_x, side_z) = (-along_z / length * width * 0.5, along_x / length * width * 0.5);
    let point = |base: [f32; 3], sign: f32| {
        vertex(
            [base[0] + side_x * sign, base[1], base[2] + side_z * sign],
            colour,
        )
    };
    let (a, b, c, d) = (
        point(from, -1.0),
        point(from, 1.0),
        point(to, 1.0),
        point(to, -1.0),
    );
    out.extend([a, b, c, a, c, d]);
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
