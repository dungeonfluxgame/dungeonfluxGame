//! The rules grid and the combatant tokens, drawn over the splats: golden glowing lines around each
//! open square on its own floor surface (draped over slopes and rubble; `grid_glow` times their
//! ripple in and out, the shader their waves), the height marks (dark ticks
//! across the walls between squares, amber climb edges and red drop edges, shown or hidden
//! together), and the combatants' figures
//! (`figures`). They are depth tested against the splats' depth (alpha-clipped, without the
//! cutaway's splats), so a wall in front hides them; each grid vertex is drawn `TOWARD_EYE_M`
//! nearer the camera so the floor's own splats never do, and each figure vertex
//! `FIGURE_TOWARD_EYE_M`. Figures write depth, so they hide one another and their own far side.
//! The effects (`effects`: lines of fire, areas, the inspected square) are drawn last, like the
//! grid. The figures are drawn before the motion blur (`motion_blur`) and write their own motion
//! since the last frame to its velocity buffer; the grid, marks and effects are drawn after it,
//! so they stay sharp.
use countersplat_render::camera::Mat4;
use wgpu::util::DeviceExt;

use crate::camera::CameraFrame;
use crate::effects::strip;
use crate::figures::Vertex;
use crate::grid_glow::BAND_M;
use crate::motion_blur::VELOCITY_FORMAT;
use crate::wire::{DRAPE_POINTS, GridView};

/// Lines sit this far above the floor, in metres.
const GRID_LIFT_M: f32 = 0.15;
/// How far towards the camera each grid vertex is drawn, in metres: more than the floor scan's
/// thickness, less than anything that should stand in front of the grid.
const TOWARD_EYE_M: f32 = 0.25;
/// The same for figures: enough to keep their bases out of the floor scan, little enough that a
/// wall beside a figure still hides it.
const FIGURE_TOWARD_EYE_M: f32 = 0.08;
/// Half the width of a grid line's glow quad, in metres; the line itself is a fraction of it.
const GRID_HALF_WIDTH_M: f32 = 0.2;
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
    out.colour = input.colour;
    let now = input.now.xy / input.now.w;
    let before = input.before.xy / max(input.before.w, 1e-4);
    let moved = (now - before) * vec2f(0.5, -0.5) * camera.size.xy;
    out.velocity = vec4f(moved, input.now.w, 0.0);
    return out;
}
";

/// The grid lines' shader. Each vertex is a point on a line's floor surface and which side of
/// the line it lies on (-1 to 1 across the glow quad); the rest is worked out per pixel from the
/// floor position, the time and the ripple (`grid_glow`), so nothing is rebuilt per frame.
const GRID_SHADER: &str = "
struct Camera {
    view_projection: mat4x4<f32>,
    eye: vec4f,
    previous: mat4x4<f32>,
    size: vec4f,
};
// time (s), ripple progress, fade, ripple reach (m) / centre x, centre z, front width (m),
// quad half width (m)
struct Glow {
    a: vec4f,
    b: vec4f,
};
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> glow: Glow;
struct GridOut {
    @builtin(position) position: vec4f,
    @location(0) across: f32,
    @location(1) floor: vec2f,
};
@vertex fn vs_grid(@location(0) position: vec3f, @location(1) across: f32) -> GridOut {
    var out: GridOut;
    let nearer = position + normalize(camera.eye.xyz - position) * camera.eye.w;
    out.position = camera.view_projection * vec4f(nearer, 1.0);
    out.across = across;
    out.floor = position.xz;
    return out;
}
@fragment fn fs_grid(input: GridOut) -> @location(0) vec4f {
    let time = glow.a.x;
    let progress = glow.a.y;
    let distance_m = distance(input.floor, glow.b.xy);
    // The ripple: a line shows once the front has passed it, and flares as it does.
    let band = glow.b.z;
    let passed = progress * (glow.a.w + band) - distance_m;
    let shown = smoothstep(0.0, band, passed);
    let flare = exp(-pow((passed - band * 0.35) / (band * 0.3), 2.0))
        * smoothstep(0.0, 0.05, progress) * (1.0 - smoothstep(0.8, 1.0, progress));
    // Two slow waves cross the floor: one travels out from the centre, one drifts diagonally.
    let wave_out = 0.5 + 0.5 * sin(distance_m * 1.1 - time * 0.9
        + sin(input.floor.x * 0.7 + time * 0.35) * 0.8);
    let wave_drift = 0.5 + 0.5 * sin(input.floor.x * 0.45 + input.floor.y * 0.3 - time * 0.5);
    let wave = 0.55 * wave_out + 0.45 * wave_drift;
    let shimmer = 0.6 + 0.4 * wave;
    // The line is thin and bright; the glow falls off softly to either side. The line breathes
    // a centimetre or so wider with the wave.
    let across_m = abs(input.across) * glow.b.w;
    let core_half = 0.03 * (1.0 + 0.3 * (wave - 0.5));
    let core = 1.0 - smoothstep(core_half * 0.4, core_half, across_m);
    let halo = exp(-pow(across_m / 0.085, 2.0));
    let edge = 1.0 - smoothstep(0.7, 1.0, abs(input.across));
    let body = (core * 0.62 + halo * 0.26) * shimmer + flare * (core * 0.5 + halo * 0.45);
    let alpha = clamp(body * shown * glow.a.z * edge, 0.0, 1.0);
    let gold = mix(vec3f(1.0, 0.7, 0.29), vec3f(1.0, 0.89, 0.6), core);
    let hot = mix(gold, vec3f(1.0, 0.95, 0.8), clamp(flare, 0.0, 1.0) * 0.6);
    return vec4f(hot, alpha);
}
";

/// The glow uniform: two vec4s (`GridGlow::uniform` and the quad's half width).
const GLOW_BYTES: u64 = 32;

/// The camera uniform: the view-projection matrix, the eye and how far toward it vertices are
/// drawn, the last frame's view-projection and the view's size.
const CAMERA_BYTES: u64 = 160;

/// The overlay's pipelines and its current lines and triangles.
pub struct Overlay {
    grid: wgpu::RenderPipeline,
    glow_uniform: wgpu::Buffer,
    glow_bind_group: wgpu::BindGroup,
    triangles: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    figure_bind_group: wgpu::BindGroup,
    figure_uniform: wgpu::Buffer,
    /// The grid's glow quads: a point and its side of the line.
    line_vertices: Option<(wgpu::Buffer, u32)>,
    mark_vertices: Option<(wgpu::Buffer, u32)>,
    figure_vertices: Option<(wgpu::Buffer, u32)>,
    /// Each figure vertex's position on the last frame.
    figure_previous: Option<wgpu::Buffer>,
    figures: wgpu::RenderPipeline,
    effect_vertices: Option<(wgpu::Buffer, u32)>,
    marks_shown: bool,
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
            source: wgpu::ShaderSource::Wgsl(GRID_SHADER.into()),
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
                format: wgpu::VertexFormat::Float32,
                offset: 12,
                shader_location: 1,
            },
        ];
        let grid = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("battlefield grid"),
            layout: Some(&grid_layout),
            vertex: wgpu::VertexState {
                module: &grid_shader,
                entry_point: Some("vs_grid"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &grid_attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &grid_shader,
                entry_point: Some("fs_grid"),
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
        });
        Self {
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
            mark_vertices: None,
            figure_vertices: None,
            figure_previous: None,
            effect_vertices: None,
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

    /// Replaces the grid lines and height marks with `grid`'s. Each square's outline follows
    /// its floor surface (`GridView::surface_m`) through its drape points, so the grid lies on
    /// slopes and rubble; a climb or drop edge follows the higher square's side.
    pub fn set_grid(&mut self, device: &wgpu::Device, grid: &GridView) {
        let last = DRAPE_POINTS - 1;
        // Drape point (`x`, `z`) of square (`col`, `row`), lifted off its surface.
        let point = |col: u16, row: u16, x: u16, z: u16, surface: f32| {
            [
                grid.origin_m[0]
                    + (f32::from(col) + f32::from(x) / f32::from(last)) * grid.square_m,
                surface + GRID_LIFT_M,
                grid.origin_m[2]
                    + (f32::from(row) + f32::from(z) / f32::from(last)) * grid.square_m,
            ]
        };
        // The drape points along each side of a square, corner to corner: north, east, south,
        // west, as (x, z).
        let side = |side: usize, step: u16| match side {
            0 => (step, 0),
            1 => (last, step),
            2 => (last - step, last),
            _ => (0, last - step),
        };
        let mut lines: Vec<[f32; 4]> = Vec::new();
        let mut marks: Vec<Vertex> = Vec::new();
        for row in 0..grid.rows {
            for col in 0..grid.cols {
                let Some(floor) = grid.height_m(col, row) else {
                    continue;
                };
                let along = |which: usize, step: u16| {
                    let (x, z) = side(which, step);
                    let surface = grid.surface_m(col, row, x, z).unwrap_or(floor);
                    point(col, row, x, z, surface)
                };
                // Each open square outlines itself on its own surface; a side it shares with a
                // neighbour at the same height is drawn once, by the neighbour to its north or
                // west, so the glow does not double up.
                for which in 0..4 {
                    let shared = match which {
                        1 => grid.height_m(col + 1, row),
                        2 => grid.height_m(col, row + 1),
                        _ => None,
                    };
                    if shared.is_some_and(|there| (there - floor).abs() <= STEP_M) {
                        continue;
                    }
                    for step in 0..last {
                        glow_strip(&mut lines, along(which, step), along(which, step + 1));
                    }
                }
                // The edge toward the east and south neighbours, marked along the higher floor's
                // side of it.
                for (next, mine, theirs) in [((col + 1, row), 1, 3), ((col, row + 1), 2, 0)] {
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
                    for step in 0..last {
                        let (from, to) = if there > floor {
                            // The neighbour's side runs the other way round its square.
                            let neighbour = |step: u16| {
                                let (x, z) = side(theirs, last - step);
                                let surface = grid.surface_m(next.0, next.1, x, z).unwrap_or(there);
                                point(next.0, next.1, x, z, surface)
                            };
                            (neighbour(step), neighbour(step + 1))
                        } else {
                            (along(mine, step), along(mine, step + 1))
                        };
                        strip(&mut marks, from, to, EDGE_WIDTH_M, colour);
                    }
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
        self.line_vertices = upload_glow(device, "battlefield grid", &lines);
        self.mark_vertices = upload(device, "battlefield height marks", &marks);
    }

    /// Gives the grid lines this frame's ripple, fade and time (`GridGlow::uniform`), before
    /// `draw_marks`.
    pub fn set_glow(&self, queue: &wgpu::Queue, glow: [f32; 8]) {
        let mut numbers = glow;
        numbers[6] = BAND_M;
        numbers[7] = GRID_HALF_WIDTH_M;
        let bytes: Vec<u8> = numbers
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        queue.write_buffer(&self.glow_uniform, 0, &bytes);
    }

    /// Replaces the figures with `triangles` (`figures::add_figure`'s), each vertex at
    /// `previous` on the last frame (the same count; otherwise the figures stood still).
    pub fn set_figures(
        &mut self,
        device: &wgpu::Device,
        triangles: &[Vertex],
        previous: &[[f32; 3]],
    ) {
        self.figure_vertices = upload(device, "battlefield figures", triangles);
        let still: Vec<[f32; 3]>;
        let previous = if previous.len() == triangles.len() {
            previous
        } else {
            still = triangles
                .iter()
                .map(|vertex| [vertex[0], vertex[1], vertex[2]])
                .collect();
            &still
        };
        self.figure_previous = (!previous.is_empty()).then(|| {
            let bytes: Vec<u8> = previous
                .iter()
                .flatten()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("battlefield figures before"),
                contents: &bytes,
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
    }

    /// Replaces the lines of fire, areas and inspect outline with `triangles` (`Effects::build`'s).
    pub fn set_effects(&mut self, device: &wgpu::Device, triangles: &[Vertex]) {
        self.effect_vertices = upload(device, "battlefield effects", triangles);
    }

    /// Gives the overlay this frame's camera and the last frame's view-projection, `previous`,
    /// before `draw_figures` and `draw_marks`.
    pub fn set_camera(&self, queue: &wgpu::Queue, frame: &CameraFrame, previous: &Mat4) {
        let matrix = frame.view_projection();
        let size = [frame.width as f32, frame.height as f32, 0.0, 0.0];
        for (buffer, toward_eye_m) in [
            (&self.uniform, TOWARD_EYE_M),
            (&self.figure_uniform, FIGURE_TOWARD_EYE_M),
        ] {
            let eye = [frame.eye[0], frame.eye[1], frame.eye[2], toward_eye_m];
            let bytes: Vec<u8> = matrix
                .iter()
                .chain(&eye)
                .chain(previous)
                .chain(&size)
                .flat_map(|value| value.to_le_bytes())
                .collect();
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
        if let (Some((buffer, count)), Some(previous)) =
            (&self.figure_vertices, &self.figure_previous)
        {
            pass.set_bind_group(0, &self.figure_bind_group, &[]);
            pass.set_pipeline(&self.figures);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.set_vertex_buffer(1, previous.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }

    /// Draws the grid, marks and effects over `color` (loaded, not cleared), tested against
    /// `depth`.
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
        if let Some((buffer, count)) = &self.line_vertices {
            pass.set_bind_group(1, &self.glow_bind_group, &[]);
            pass.set_pipeline(&self.grid);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
        for (buffer, count) in [marks, &self.effect_vertices].into_iter().flatten() {
            pass.set_pipeline(&self.triangles);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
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

/// The two triangles of a grid line from `from` to `to`, each corner with its side of the line.
fn glow_strip(out: &mut Vec<[f32; 4]>, from: [f32; 3], to: [f32; 3]) {
    let (along_x, along_z) = (to[0] - from[0], to[2] - from[2]);
    let length = along_x.hypot(along_z).max(f32::EPSILON);
    let (side_x, side_z) = (
        -along_z / length * GRID_HALF_WIDTH_M,
        along_x / length * GRID_HALF_WIDTH_M,
    );
    let corner = |base: [f32; 3], side: f32| {
        [
            base[0] + side_x * side,
            base[1],
            base[2] + side_z * side,
            side,
        ]
    };
    let (a, b, c, d) = (
        corner(from, -1.0),
        corner(from, 1.0),
        corner(to, 1.0),
        corner(to, -1.0),
    );
    out.extend([a, b, c, a, c, d]);
}

fn upload_glow(
    device: &wgpu::Device,
    label: &str,
    vertices: &[[f32; 4]],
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
