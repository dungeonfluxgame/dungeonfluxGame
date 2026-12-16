use crate::figures::Vertex;
use crate::motion_blur::VELOCITY_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::sprites::SpriteVertex;
use crate::vfx::MAX_FAMILIES;
use crate::vfx_shapes::VfxVertex;

pub(super) const SHADER: &str = include_str!("../vfx.wgsl");
/// The stage uniform: two matrices, the eye and clock, the view's size and the family table.
pub(super) const STAGE_BYTES: u64 = 160 + MAX_FAMILIES as u64 * 32;

/// A grow-only vertex buffer reused across frames via `queue.write_buffer`.
pub(super) struct DynamicVertexBuffer {
    label: &'static str,
    buffer: Option<wgpu::Buffer>,
    capacity_bytes: u64,
    used_bytes: u64,
    count: u32,
}

impl DynamicVertexBuffer {
    pub(super) fn new(label: &'static str) -> Self {
        Self {
            label,
            buffer: None,
            capacity_bytes: 0,
            used_bytes: 0,
            count: 0,
        }
    }

    pub(super) fn upload<const N: usize>(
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
        self.count = vertices.len() as u32;
    }

    pub(super) fn slice(&self) -> Option<(wgpu::BufferSlice<'_>, u32)> {
        if self.count == 0 {
            return None;
        }
        let buffer = self.buffer.as_ref()?;
        Some((buffer.slice(0..self.used_bytes), self.count))
    }
}

pub(super) struct Pipelines<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) shader: &'a wgpu::ShaderModule,
    pub(super) layout: &'a wgpu::PipelineLayout,
}

impl Pipelines<'_> {
    fn pipeline(
        &self,
        label: &str,
        entries: (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        targets: &[Option<wgpu::ColorTargetState>],
        depth_write: bool,
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(self.layout),
                vertex: wgpu::VertexState {
                    module: self.shader,
                    entry_point: Some(entries.0),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: self.shader,
                    entry_point: Some(entries.1),
                    compilation_options: Default::default(),
                    targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth_write.then_some(wgpu::DepthStencilState {
                    format: countersplat_render::DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
    }

    /// Opaque targets: the colour replaced and the velocity written.
    fn moving_targets() -> [Option<wgpu::ColorTargetState>; 2] {
        [
            Some(wgpu::ColorTargetState {
                format: SCENE_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: VELOCITY_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ]
    }

    pub(super) fn pieces(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32x2, 4 => Float32x4,
            5 => Float32
        ];
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VfxVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let targets = [Some(wgpu::ColorTargetState {
            format: SCENE_FORMAT,
            blend: Some(premultiplied),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        self.pipeline(
            "battlefield effects",
            ("vs_piece", "fs_piece"),
            &buffers,
            &targets,
            false,
        )
    }

    pub(super) fn solids(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let previous = wgpu::vertex_attr_array![2 => Float32x3];
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &previous,
            }),
        ];
        let mut targets = Self::moving_targets();
        if let Some(colour) = &mut targets[0] {
            colour.blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        }
        self.pipeline(
            "battlefield missiles",
            ("vs_solid", "fs_solid"),
            &buffers,
            &targets,
            true,
        )
    }

    pub(super) fn sprites(&self) -> wgpu::RenderPipeline {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32, 3 => Float32x4, 5 => Float32x4
        ];
        let previous = wgpu::vertex_attr_array![4 => Float32x3];
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<SpriteVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &previous,
            }),
        ];
        self.pipeline(
            "battlefield sprites",
            ("vs_sprite", "fs_sprite"),
            &buffers,
            &Self::moving_targets(),
            true,
        )
    }
}

pub(super) fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    pictures: &wgpu::Texture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let view = pictures.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("battlefield vfx bindings"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// How many mip levels a picture `size` gets, down to about 16 pixels on its shorter side.
pub(crate) fn mip_levels(size: [u32; 2]) -> u32 {
    (size[0].min(size[1]) / 16).max(1).ilog2() + 1
}

/// A sprite array of `layers` pictures `size` in pixels.
pub(crate) fn sprite_array(device: &wgpu::Device, size: [u32; 2], layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("battlefield sprite pictures"),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: layers.max(1),
        },
        mip_level_count: mip_levels(size),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Writes picture `rgba` and its smaller mips to `layer` of `texture`.
pub(crate) fn write_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: [u32; 2],
    layer: u32,
    rgba: &[u8],
) {
    let mut level_size = size;
    let mut pixels = rgba.to_vec();
    for level in 0..mip_levels(size) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(level_size[0] * 4),
                rows_per_image: Some(level_size[1]),
            },
            wgpu::Extent3d {
                width: level_size[0],
                height: level_size[1],
                depth_or_array_layers: 1,
            },
        );
        (pixels, level_size) = halve(&pixels, level_size);
    }
}

/// A picture at half the size, each pixel the alpha-weighted mean of four, so transparent edges
/// do not darken it.
fn halve(rgba: &[u8], size: [u32; 2]) -> (Vec<u8>, [u32; 2]) {
    let half = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
    let mut out = vec![0_u8; (half[0] * half[1] * 4) as usize];
    for y in 0..half[1] {
        for x in 0..half[0] {
            let mut sum = [0_u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(size[0] - 1), (y * 2 + dy).min(size[1] - 1));
                let at = ((sy * size[0] + sx) * 4) as usize;
                let alpha = u32::from(rgba[at + 3]);
                for channel in 0..3 {
                    sum[channel] += u32::from(rgba[at + channel]) * alpha;
                }
                sum[3] += alpha;
            }
            let at = ((y * half[0] + x) * 4) as usize;
            for channel in 0..3 {
                out[at + channel] = (sum[channel] / sum[3].max(1)) as u8;
            }
            out[at + 3] = (sum[3] / 4) as u8;
        }
    }
    (out, half)
}
