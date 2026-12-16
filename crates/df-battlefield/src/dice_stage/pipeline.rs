//! WebGPU pipeline, numeral atlas, vertex buffers, and render pass encoding for the dice stage.

use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, Document, HtmlCanvasElement};
use wgpu::util::DeviceExt;

use countersplat_render::DEPTH_FORMAT;

use crate::dice_mesh::{
    ATLAS_COLUMNS, ATLAS_ROWS, DiceVertex, GLYPHS, Material, die_triangles, tray_triangles,
};
use crate::dice_moment::Playing;
use crate::motion_blur::VELOCITY_FORMAT;
use crate::vfx_stage::{sprite_array, write_layer};

use super::pack::{DIE_FLOATS, GLOBALS_BYTES, MOST_DICE, vertex_bytes};
use super::{BattleThrow, MomentKey, TrayTarget};

const SHADER: &str = include_str!("../dice.wgsl");
/// One numeral cell of the atlas, in pixels.
const CELL_PIXELS: u32 = 128;

struct Mesh {
    buffer: wgpu::Buffer,
    count: u32,
    shadows: u32,
}

pub(super) struct DicePipeline {
    scene: wgpu::RenderPipeline,
    underlay: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    dice: wgpu::Buffer,
    tray: Option<(wgpu::Buffer, u32)>,
    /// The playing moment's dice triangles, built for its key (sequence number, start).
    dice_mesh: Option<(MomentKey, Option<Mesh>)>,
    depth: Option<(wgpu::TextureView, [u32; 2])>,
}

impl DicePipeline {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        document: &Document,
        format: wgpu::TextureFormat,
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
            scene,
            underlay,
            bind_group,
            globals,
            dice,
            tray,
            dice_mesh: None,
            depth: None,
        }
    }

    pub(super) fn clear_mesh(&mut self) {
        self.dice_mesh = None;
    }

    pub(super) fn ensure_dice_mesh(
        &mut self,
        device: &wgpu::Device,
        key: MomentKey,
        playing: &Playing,
        is_battle: bool,
    ) {
        if self.dice_mesh.as_ref().map(|(shown, _)| *shown) == Some(key) {
            return;
        }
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
            if is_battle {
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

    pub(super) fn write_uniforms(&self, queue: &wgpu::Queue, globals: &[u8], dice: &[u8]) {
        queue.write_buffer(&self.globals, 0, globals);
        queue.write_buffer(&self.dice, 0, dice);
    }

    pub(super) fn draw_pass(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &TrayTarget<'_>,
        shot: Option<&BattleThrow<'_>>,
        preview: bool,
    ) {
        let size = target.size;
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
                    load: if preview {
                        wgpu::LoadOp::Clear(1.0)
                    } else {
                        wgpu::LoadOp::Load
                    },
                    store: if preview {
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
