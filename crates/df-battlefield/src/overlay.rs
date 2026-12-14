//! The rules grid and the combatant tokens, drawn over the splats: the grid as a quiet hint (the
//! phones carry the exact board): hairline gold crosses at the intersections of straight sides
//! laid on the floor, gathering light round the acting figure (`grid_glow::grid_edges` lays them,
//! `GridGlow` times their ripple, focus and highlights, `grid.wgsl` draws them; the full lines are
//! a dev toggle), the height marks (dark ticks across the walls between squares,
//! amber climb edges and red drop edges, shown or hidden together), the smoke under each figure
//! (`bases`, `bases.wgsl`), and the combatants' figures
//! (`figures`). They are depth tested against the splats' depth (alpha-clipped, without the
//! cutaway's splats), so a wall in front hides them; each grid vertex is drawn `TOWARD_EYE_M`
//! nearer the camera so the floor's own splats never do, and each figure vertex
//! `FIGURE_TOWARD_EYE_M`. Figures write depth, so they hide one another and their own far side.
//! The effects (`effects`: lines of fire, areas, the inspected square) are drawn last, like the
//! grid. The figures are drawn before the motion blur (`motion_blur`) and write their own motion
//! since the last frame to its velocity buffer; the bases, grid, marks and effects are drawn after
//! it, so they stay sharp.
use wgpu::util::DeviceExt;

use countersplat_render::camera::Mat4;

use crate::bases::{BaseInstance, BaseLooks, FigureBase};
use crate::camera::CameraFrame;
use crate::effects::strip;
use crate::figures::Vertex;
use crate::grid_glow::{
    ArrivalFrame, BAND_M, CLIMB_COLOUR, DROP_COLOUR, GridEdge, HEIGHT_MARKS_AT_START, LINE_LIFT_M,
    WALL_COLOUR, grid_edges,
};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::wire::GridView;

/// How far towards the camera each grid vertex is drawn, in metres: more than the floor scan's
/// thickness, less than anything that should stand in front of the grid.
const TOWARD_EYE_M: f32 = 0.25;
/// The same for figures: enough to keep their bases out of the floor scan, little enough that a
/// wall beside a figure still hides it.
const FIGURE_TOWARD_EYE_M: f32 = 0.08;
/// Half the width of a grid line's ribbon on the floor, in metres: room for the hairline (at most
/// 1.5 cm, `grid.wgsl`) and its faint soft edge at any distance the camera films from.
const RIBBON_HALF_WIDTH_M: f32 = 0.04;
/// How tall the curtain quad standing on each grid line is, in metres: the full lines' glow;
/// the marks' glow fades out within its lowest 3.5 cm (`grid.wgsl`).
const CURTAIN_HEIGHT_M: f32 = 0.09;
/// A wall tick's length as a share of a square, and its width in metres.
const WALL_TICK_SHARE: f32 = 0.5;
const WALL_TICK_WIDTH_M: f32 = 0.04;
/// A climb or drop edge's width in metres.
const EDGE_WIDTH_M: f32 = 0.04;
/// Floors more than a step (`grid_glow::STEP_M`) and up to this far apart make the higher edge a
/// climb, and beyond it a drop. Display only: what a height change costs is the rules'
/// (`data/movement.lua`).
const CLIMB_M: f32 = 1.5;
/// Bytes in one base instance (`bases::BaseInstance`).
const BASE_BYTES: usize = std::mem::size_of::<BaseInstance>();
/// Room for this many bases before the instance buffer grows.
const BASES_AT_FIRST: usize = 32;

const SHADER: &str = "
struct Camera {
    view_projection: mat4x4<f32>,
    // the eye, then how far toward it each vertex is drawn
    eye: vec4f,
    // the last frame's view-projection, for the figures' motion
    previous: mat4x4<f32>,
    // the view's width and height in pixels
    size: vec4f,
};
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

struct FigureOut {
    @builtin(position) position: vec4f,
    @location(0) colour: vec4f,
    @location(1) now: vec4f,
    @location(2) before: vec4f,
    @location(3) coat: vec3f,
};
@vertex fn vs_figure(
    @location(0) position: vec3f,
    @location(1) colour: vec4f,
    @location(2) previous: vec3f,
) -> FigureOut {
    var out: FigureOut;
    let toward = normalize(camera.eye.xyz - position) * camera.eye.w;
    out.position = camera.view_projection * vec4f(position + toward, 1.0);
    out.now = out.position;
    out.before = camera.previous * vec4f(previous + toward, 1.0);
    // Decode model coordinates before interpolation so the strands stay put in motion.
    let packed = u32(max(0.0, colour.a - 2.0));
    out.coat = vec3f(vec3u(packed, packed >> 8u, packed >> 16u) & vec3u(255u))
        / vec3f(508.0,204.0,122.0);
    out.colour = colour;
    return out;
}
struct FigureColour {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};
// The velocity is the pixels moved since the last frame, x right and y down, then the distance
// from the eye's plane (the clip position's w).
@fragment fn fs_figure(input: FigureOut) -> FigureColour {
    var out: FigureColour;
    let p = input.coat;
    let uv = vec3f(p.x + 0.22*p.z, p.y - 0.38*p.z, p.z) * vec3f(84.0, 94.0, 13.0);
    let fine = 1.0 - smoothstep(0.88, 3.3, length(fwidth(uv)));
    out.colour = input.colour;
    if input.colour.a > 1.5 {
        // Tangent-aligned flecks, fixed to the moving mesh. Fade before
        // individual fibers become narrower than a pixel on the battle grid.
        var seed = fract(floor(uv) * vec3f(0.1031, 0.1030, 0.0973));
        seed += vec3f(dot(seed, seed.yxz + vec3f(33.33)));
        let fleck = fract((seed.x + seed.y) * seed.z) - 0.5;
        let guard = 0.055 * sin(uv.x * 0.23 + uv.y * 0.57 + uv.z * 0.14);
        out.colour = vec4f(input.colour.rgb * (1.0 + fine * (0.57 * fleck + guard)),1.0);
    }
    let now = input.now.xy / input.now.w;
    let before = input.before.xy / max(input.before.w, 1e-4);
    let moved = (now - before) * vec2f(0.5, -0.5) * camera.size.xy;
    out.velocity = vec4f(moved, input.now.w, 0.0);
    return out;
}
";

/// The grid's four base vec4s followed by the bounded arrival data.
const GLOW_BYTES: u64 = 64 + size_of::<ArrivalFrame>() as u64;

/// The camera uniform: the view-projection matrix, the eye and how far toward it vertices are
/// drawn, the last frame's view-projection and the view's size.
const CAMERA_BYTES: u64 = 160;

/// The overlay's pipelines and its current lines and triangles.
pub struct Overlay {
    grid: wgpu::RenderPipeline,
    earth: wgpu::RenderPipeline,
    glow_uniform: wgpu::Buffer,
    glow_bind_group: wgpu::BindGroup,
    triangles: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    figure_bind_group: wgpu::BindGroup,
    figure_uniform: wgpu::Buffer,
    /// The grid lines' ribbons and curtains: a point, then its place on the line
    /// (`line_quads`).
    line_vertices: Option<(wgpu::Buffer, u32)>,
    edge_count: u32,
    pulse_visible: bool,
    /// The smoke under each figure: its pipeline, instance buffer and room, the instances drawn
    /// and their transitions.
    bases: wgpu::RenderPipeline,
    base_instances: wgpu::Buffer,
    base_room: usize,
    base_count: u32,
    base_looks: BaseLooks,
    base_scratch: Vec<BaseInstance>,
    base_bytes: Vec<u8>,
    mark_vertices: Option<(wgpu::Buffer, u32)>,
    figure_vertices: DynamicVertexBuffer,
    /// Each figure vertex's position on the last frame.
    figure_previous: DynamicVertexBuffer,
    figures: wgpu::RenderPipeline,
    effect_vertices: DynamicVertexBuffer,
    upload_bytes: Vec<u8>,
    previous_scratch: Vec<[f32; 3]>,
    marks_shown: bool,
    /// Whether the grid draws every side whole (the dev toggle) rather than the quiet marks.
    full_lines: bool,
}

/// A grow-only vertex buffer reused across frames via `queue.write_buffer`.
struct DynamicVertexBuffer {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
    capacity_bytes: u64,
    used_bytes: u64,
    count: u32,
}

impl DynamicVertexBuffer {
    fn new(label: &'static str) -> Self {
        Self {
            label,
            buffer: None,
            capacity_bytes: 0,
            used_bytes: 0,
            count: 0,
        }
    }

    fn upload<const N: usize>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[[f32; N]],
        scratch: &mut Vec<u8>,
    ) {
        if vertices.is_empty() {
            self.used_bytes = 0;
            self.count = 0;
            return;
        }
        scratch.clear();
        scratch.extend(
            vertices
                .iter()
                .flatten()
                .flat_map(|value| value.to_le_bytes()),
        );
        let needed = scratch.len() as u64;
        if self.buffer.is_none() || needed > self.capacity_bytes {
            let next_capacity = needed.next_power_of_two().max(256);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: next_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.capacity_bytes = next_capacity;
        }
        if let Some(buffer) = &self.buffer {
            queue.write_buffer(buffer, 0, scratch);
        }
        self.used_bytes = needed;
        // A battlefield has at most some tens of thousands of vertices.
        self.count = vertices.len() as u32;
    }

    fn slice(&self) -> Option<(wgpu::BufferSlice<'_>, u32)> {
        if self.count == 0 {
            return None;
        }
        let buffer = self.buffer.as_ref()?;
        Some((buffer.slice(0..self.used_bytes), self.count))
    }
}

impl Overlay {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let camera_buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("battlefield overlay camera"),
                size: CAMERA_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let (uniform, figure_uniform) = (camera_buffer(), camera_buffer());
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield overlay bindings"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // The figures' fragments read the view's size for their motion.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("battlefield overlay bindings"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            })
        };
        let (bind_group, figure_bind_group) = (bind(&uniform), bind(&figure_uniform));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield overlay shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield overlay pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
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
        let previous_attributes = [wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 2,
        }];
        let vertices = Some(wgpu::VertexBufferLayout {
            array_stride: 28,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        });
        let previous = Some(wgpu::VertexBufferLayout {
            array_stride: 12,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &previous_attributes,
        });
        let colour = Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        });
        let velocity = Some(wgpu::ColorTargetState {
            format: VELOCITY_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        });
        let marks = [vertices.clone()];
        let figure_buffers = [vertices, previous];
        let mark_targets = [colour.clone()];
        let figure_targets = [colour, velocity];
        // The marks' pipelines, or the figures' (`figure`) with their motion.
        let pipeline = |figure: bool| {
            let (entries, buffers, targets): (_, &[_], &[_]) = if figure {
                (("vs_figure", "fs_figure"), &figure_buffers, &figure_targets)
            } else {
                (("vs_main", "fs_main"), &marks, &mark_targets)
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("battlefield overlay"),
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
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: countersplat_render::DEPTH_FORMAT,
                    depth_write_enabled: Some(figure),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let glow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield grid glow"),
            size: GLOW_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield grid glow bindings"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let glow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield grid glow bindings"),
            layout: &glow_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: glow_uniform.as_entire_binding(),
            }],
        });
        let grid_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield grid shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("grid.wgsl").into()),
        });
        let grid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield grid pipeline"),
            bind_group_layouts: &[Some(&layout), Some(&glow_layout)],
            immediate_size: 0,
        });
        let grid_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 40,
                shader_location: 3,
            },
        ];
        let surface = |name: &'static str, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&grid_layout),
                vertex: wgpu::VertexState {
                    module: &grid_shader,
                    entry_point: Some("vs_grid"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<LineVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &grid_attributes,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &grid_shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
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
        let grid = surface(
            "fs_grid",
            &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(ADDITIVE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        );
        // Modulate the scan in linear light. Preserve both its alpha and
        // the camera motion already written to the velocity attachment.
        let earth = surface(
            "fs_earth",
            &[
                Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Dst,
                            dst_factor: wgpu::BlendFactor::Zero,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                }),
                Some(wgpu::ColorTargetState {
                    format: VELOCITY_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                }),
            ],
        );
        Self {
            earth,
            bases: base_pipeline(device, format, &pipeline_layout),
            base_instances: base_buffer(device, BASES_AT_FIRST),
            base_room: BASES_AT_FIRST,
            base_count: 0,
            base_looks: BaseLooks::default(),
            base_scratch: Vec::new(),
            base_bytes: Vec::new(),
            grid,
            glow_uniform,
            glow_bind_group,
            triangles: pipeline(false),
            figures: pipeline(true),
            bind_group,
            uniform,
            figure_bind_group,
            figure_uniform,
            line_vertices: None,
            edge_count: 0,
            pulse_visible: false,
            mark_vertices: None,
            figure_vertices: DynamicVertexBuffer::new("battlefield figures"),
            figure_previous: DynamicVertexBuffer::new("battlefield figures before"),
            effect_vertices: DynamicVertexBuffer::new("battlefield effects"),
            upload_bytes: Vec::new(),
            previous_scratch: Vec::new(),
            marks_shown: HEIGHT_MARKS_AT_START,
            full_lines: false,
        }
    }

    /// Whether the height marks are drawn.
    pub fn marks_shown(&self) -> bool {
        self.marks_shown
    }

    pub fn show_marks(&mut self, shown: bool) {
        self.marks_shown = shown;
    }

    /// Whether the grid draws every side whole rather than the quiet intersection marks.
    pub fn full_lines(&self) -> bool {
        self.full_lines
    }

    pub fn set_full_lines(&mut self, full: bool) {
        self.full_lines = full;
    }

    /// Replaces the grid lines and height marks with `grid`'s: each line straight along its
    /// square's side (`grid_edges`), a climb or drop edge along the higher square's line.
    pub fn set_grid(&mut self, device: &wgpu::Device, grid: &GridView) {
        let mut lines: Vec<LineVertex> = Vec::new();
        let mut marks: Vec<Vertex> = Vec::new();
        let edges = grid_edges(grid);
        let heights = crate::grid_glow::joined_heights(&edges);
        for (edge, joined) in edges.iter().zip(heights) {
            line_quads(&mut lines, edge, joined);
            if let Some(drop_m) = edge.drop_m {
                let colour = if drop_m <= CLIMB_M {
                    CLIMB_COLOUR
                } else {
                    DROP_COLOUR
                };
                strip(&mut marks, edge.ends[0], edge.ends[1], EDGE_WIDTH_M, colour);
            }
        }
        for &[col, row, to_col, to_row] in &grid.walls {
            let (from, to) = (
                grid.square_centre_m(col, row),
                grid.square_centre_m(to_col, to_row),
            );
            let middle = [
                (from[0] + to[0]) * 0.5,
                from[1].max(to[1]) + LINE_LIFT_M,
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
        self.edge_count = lines.len() as u32;
        // Appended to the same vertex buffer. Idle frames submit only edges.
        for tile in crate::grid_glow::pulse_tiles(grid) {
            let [a, b, c, d] =
                tile.map(|[x, y, z]| [x, y, z, 0., 0., 2., 0., grid.square_m, 0., 0., 0.]);
            lines.extend([a, b, c, a, c, d]);
        }
        self.line_vertices = upload_glow(device, "battlefield grid", &lines);
        self.mark_vertices = upload(device, "battlefield height marks", &marks);
    }

    /// Gives the grid lines this frame's ripple, fade and time (`GridGlow::uniform`), before
    /// `draw_marks`.
    pub fn set_glow(
        &mut self,
        queue: &wgpu::Queue,
        glow: [f32; 16],
        arrival: Option<&ArrivalFrame>,
    ) {
        self.pulse_visible = arrival.is_some_and(ArrivalFrame::pulse_visible);
        let mut numbers = glow;
        numbers[6] = BAND_M;
        numbers[7] = RIBBON_HALF_WIDTH_M;
        numbers[11] = if self.full_lines { 1.0 } else { 0.0 };
        let mut bytes = [0_u8; GLOW_BYTES as usize];
        for (index, value) in numbers.iter().enumerate() {
            let at = index * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut used = 64;
        let extra = arrival.map_or(&[[0.; 4]][..], ArrivalFrame::used);
        for value in extra.as_flattened() {
            bytes[used..used + 4].copy_from_slice(&value.to_le_bytes());
            used += 4;
        }
        queue.write_buffer(&self.glow_uniform, 0, &bytes[..used]);
    }

    pub(crate) fn draw_shadow(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some((buffer, count)) = self.figure_vertices.slice() {
            pass.set_vertex_buffer(0, buffer);
            pass.draw(0..count, 0..1);
        }
    }

    /// Replaces the figures with `triangles` (`figures::add_figure`'s), each vertex at
    /// `previous` on the last frame (the same count; otherwise the figures stood still).
    pub fn set_figures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        triangles: &[Vertex],
        previous: &[[f32; 3]],
    ) {
        self.figure_vertices
            .upload(device, queue, triangles, &mut self.upload_bytes);
        if previous.len() == triangles.len() {
            self.figure_previous
                .upload(device, queue, previous, &mut self.upload_bytes);
        } else {
            self.previous_scratch.clear();
            self.previous_scratch.extend(
                triangles
                    .iter()
                    .map(|vertex| [vertex[0], vertex[1], vertex[2]]),
            );
            self.figure_previous.upload(
                device,
                queue,
                &self.previous_scratch,
                &mut self.upload_bytes,
            );
        }
    }

    /// Sets the smoke under each of `figures` at `now_ms` (`BaseLooks::instances`), on squares
    /// `square_m` wide; called every frame, since the smoke moves.
    pub fn set_bases(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        figures: &[FigureBase<'_>],
        square_m: f32,
        now_ms: f64,
    ) {
        self.base_looks
            .instances(figures, square_m, now_ms, &mut self.base_scratch);
        if self.base_scratch.len() > self.base_room {
            self.base_room = self.base_scratch.len().next_power_of_two();
            self.base_instances = base_buffer(device, self.base_room);
        }
        self.base_bytes.clear();
        self.base_bytes.extend(
            self.base_scratch
                .iter()
                .flatten()
                .flat_map(|value| value.to_le_bytes()),
        );
        queue.write_buffer(&self.base_instances, 0, &self.base_bytes);
        // A battle has at most some tens of combatants.
        self.base_count = self.base_scratch.len() as u32;
    }

    /// Replaces the lines of fire, areas and inspect outline with `triangles` (`Effects::build`'s).
    pub fn set_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        triangles: &[Vertex],
    ) {
        self.effect_vertices
            .upload(device, queue, triangles, &mut self.upload_bytes);
    }

    /// Gives the overlay this frame's camera and the last frame's view-projection, `previous`,
    /// before `draw_figures` and `draw_marks`.
    pub fn set_camera(&self, queue: &wgpu::Queue, frame: &CameraFrame, previous: &Mat4) {
        let matrix = frame.view_projection();
        let size = [frame.width as f32, frame.height as f32, 0.0, 0.0];
        let mut bytes = [0_u8; CAMERA_BYTES as usize];
        for (buffer, toward_eye_m) in [
            (&self.uniform, TOWARD_EYE_M),
            (&self.figure_uniform, FIGURE_TOWARD_EYE_M),
        ] {
            let eye = [frame.eye[0], frame.eye[1], frame.eye[2], toward_eye_m];
            for (index, value) in matrix
                .iter()
                .chain(&eye)
                .chain(previous)
                .chain(&size)
                .enumerate()
            {
                let at = index * 4;
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            queue.write_buffer(buffer, 0, &bytes);
        }
    }

    /// Draws the figures over `color` (loaded, not cleared), tested against and writing `depth`,
    /// and writes their motion since the last frame to `velocity` (cleared first when
    /// `clear_velocity`, as when the motion blur did not write the camera's motion there).
    pub fn draw_figures(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        clear_velocity: bool,
        outdoors: bool,
    ) {
        let attachment = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let velocity_load = if clear_velocity {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("battlefield figures"),
            color_attachments: &[
                attachment(color, wgpu::LoadOp::Load),
                attachment(velocity, velocity_load),
            ],
            depth_stencil_attachment: Some(depth_attachment(depth)),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if outdoors
            && let Some((buffer, count)) = &self.line_vertices
            && self.edge_count < *count
        {
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, &self.glow_bind_group, &[]);
            pass.set_pipeline(&self.earth);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(self.edge_count..*count, 0..1);
        }
        if let (Some((buffer, count)), Some((previous, _))) =
            (self.figure_vertices.slice(), self.figure_previous.slice())
        {
            pass.set_bind_group(0, &self.figure_bind_group, &[]);
            pass.set_pipeline(&self.figures);
            pass.set_vertex_buffer(0, buffer);
            pass.set_vertex_buffer(1, previous);
            pass.draw(0..count, 0..1);
        }
    }

    /// Draws the bases, grid, marks and effects over `color` (loaded, not cleared), tested
    /// against `depth`.
    pub fn draw_marks(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("battlefield marks"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(depth_attachment(depth)),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let marks = if self.marks_shown {
            &self.mark_vertices
        } else {
            &None
        };
        pass.set_bind_group(0, &self.bind_group, &[]);
        if self.base_count > 0 {
            pass.set_pipeline(&self.bases);
            pass.set_vertex_buffer(0, self.base_instances.slice(..));
            pass.draw(0..BASE_VERTICES, 0..self.base_count);
        }
        if let Some((buffer, count)) = &self.line_vertices {
            pass.set_bind_group(1, &self.glow_bind_group, &[]);
            pass.set_pipeline(&self.grid);
            pass.set_vertex_buffer(0, buffer.slice(..));
            let end = if self.pulse_visible {
                *count
            } else {
                self.edge_count
            };
            pass.draw(0..end, 0..1);
        }
        if let Some((buffer, count)) = marks {
            pass.set_pipeline(&self.triangles);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
        if let Some((slice, count)) = self.effect_vertices.slice() {
            pass.set_pipeline(&self.triangles);
            pass.set_vertex_buffer(0, slice);
            pass.draw(0..count, 0..1);
        }
    }
}

/// The depth the overlay tests against, kept for the passes after it.
fn depth_attachment(depth: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view: depth,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    }
}

/// A grid line's vertex: a point, then its place on the line (across the ribbon -1 to 1, up the
/// curtain in metres, and 1 on the curtain), then how far along the line it is and the line's
/// length and the side's midpoint (x,z) in metres, as `grid.wgsl` reads it.
type LineVertex = [f32; 11];

/// The blend that adds light: the grid lines glow over whatever is under them.
const ADDITIVE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Vertices a base draws: the pool on the floor, then the wisp (`bases.wgsl`).
const BASE_VERTICES: u32 = 12;

/// `edge`'s two quads: its ribbon lying on the floor and its curtain standing on it.
fn line_quads(out: &mut Vec<LineVertex>, edge: &GridEdge, joined: [f32; 2]) {
    let [from, to] = edge.ends;
    let (along_x, along_z) = (to[0] - from[0], to[2] - from[2]);
    let length = along_x.hypot(along_z).max(f32::EPSILON);
    let (side_x, side_z) = (
        -along_z / length * RIBBON_HALF_WIDTH_M,
        along_x / length * RIBBON_HALF_WIDTH_M,
    );
    let ends = [(from, 0.0), (to, length)];
    let flat = |(base, along): ([f32; 3], f32), side: f32| {
        [
            base[0] + side_x * side,
            base[1],
            base[2] + side_z * side,
            side,
            0.0,
            0.0,
            along,
            length,
            (from[0] + to[0]) * 0.5,
            (from[2] + to[2]) * 0.5,
            joined[usize::from(along > 0.)] - base[1],
        ]
    };
    let (a, b, c, d) = (
        flat(ends[0], -1.0),
        flat(ends[0], 1.0),
        flat(ends[1], 1.0),
        flat(ends[1], -1.0),
    );
    out.extend([a, b, c, a, c, d]);
    let upright = |(base, along): ([f32; 3], f32), rise_m: f32| {
        [
            base[0],
            base[1] + rise_m,
            base[2],
            0.0,
            rise_m,
            1.0,
            along,
            length,
            (from[0] + to[0]) * 0.5,
            (from[2] + to[2]) * 0.5,
            joined[usize::from(along > 0.)] - base[1],
        ]
    };
    let (a, b, c, d) = (
        upright(ends[0], 0.0),
        upright(ends[1], 0.0),
        upright(ends[1], CURTAIN_HEIGHT_M),
        upright(ends[0], CURTAIN_HEIGHT_M),
    );
    out.extend([a, b, c, a, c, d]);
}

/// The bases' pipeline: one instance a figure, alpha blended so the floor shows through, depth
/// tested without writing.
fn base_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("battlefield bases shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("bases.wgsl").into()),
    });
    let attributes = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 16,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 32,
            shader_location: 2,
        },
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("battlefield bases"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_base"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: BASE_BYTES as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attributes,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_base"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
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
}

/// An instance buffer with room for `room` bases.
fn base_buffer(device: &wgpu::Device, room: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("battlefield bases"),
        size: (room * BASE_BYTES) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_glow(
    device: &wgpu::Device,
    label: &str,
    vertices: &[LineVertex],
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
    // A battlefield has at most some tens of thousands of vertices.
    Some((buffer, vertices.len() as u32))
}
