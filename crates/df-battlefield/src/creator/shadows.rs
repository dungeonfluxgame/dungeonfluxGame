//! A single soft directional footprint atlas for the entire creator stage.
use super::*;
use crate::{camera::CameraFrame, cloth_stage::CLOTH_VERTEX_STRIDE};

const SIDE: u32 = 2048;
const CONTACTS: usize = 64;
const LEVELS: u32 = 6;
const MASK: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub(crate) fn stage_sun(doc: &Document, level: &str, light: &mut PbrLightSettings) {
    let default = PbrLightSettings::default();
    let (az, el) = if level.starts_with("34eb266d") {
        (4.0, 25.0)
    } else {
        (default.sun_azimuth_deg, default.sun_elevation_deg)
    };
    light.sun_azimuth_deg = az;
    light.sun_elevation_deg = el;
    for (id, angle) in [("cc-sun-az", az), ("cc-sun-el", el)] {
        if let Some(input) = get_input(doc, id) {
            input.set_value(&angle.to_string());
        }
        set_text(doc, &format!("{id}-v"), &format!("{angle:.0}\u{b0}"));
    }
}

pub(super) fn bind(app: &Rc<RefCell<CreatorApp>>, doc: &Document) -> Result<(), String> {
    on_id(app, doc, "cc-shadow-on", "change", |st, _| {
        st.shadows.enabled = get_input(&st.document, "cc-shadow-on").is_some_and(|i| i.checked());
    })?;
    for id in ["cc-shadow-strength", "cc-shadow-softness"] {
        on_id(app, doc, id, "input", move |st, ev| {
            if let Some(value) = input_f32(ev) {
                if id == "cc-shadow-strength" {
                    st.shadows.strength = value;
                } else {
                    st.shadows.softness = value;
                }
                set_text(&st.document, &format!("{id}-v"), &format!("{value:.2}"));
            }
        })?;
    }
    Ok(())
}

pub(crate) struct Shadows {
    pub sun_edited: bool,
    enabled: bool,
    strength: f32,
    softness: f32,
    frame: wgpu::Buffer,
    common: wgpu::BindGroup,
    skinned: wgpu::RenderPipeline,
    garment: wgpu::RenderPipeline,
    contact: wgpu::RenderPipeline,
    procedural: wgpu::RenderPipeline,
    reduce: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    levels: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    filtered: wgpu::BindGroup,
    scan_layout: wgpu::BindGroupLayout,
    scan: Option<(wgpu::Texture, wgpu::BindGroup)>,
}

impl Shadows {
    pub fn active(&self) -> bool {
        self.enabled && self.strength > 0.0
    }

    pub fn new(device: &wgpu::Device, figure: &wgpu::BindGroupLayout) -> Self {
        use wgpu::*;
        let shader = device.create_shader_module(include_wgsl!("shadows.wgsl"));
        let layout = |entries: &[BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("creator shadows"),
                entries,
            })
        };
        let texture = |binding, sample_type| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            count: None,
            ty: BindingType::Texture {
                sample_type,
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let frame_layout = layout(&[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                count: None,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::FRAGMENT,
                count: None,
                ty: BindingType::Sampler(SamplerBindingType::Filtering),
            },
        ]);
        let mask_layout = layout(&[texture(2, TextureSampleType::Float { filterable: true })]);
        let scan_layout = layout(&[
            texture(0, TextureSampleType::Float { filterable: false }),
            texture(1, TextureSampleType::Depth),
        ]);
        let frame = device.create_buffer(&BufferDescriptor {
            label: Some("shadow parameters"),
            size: 128 + 16 * CONTACTS as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        });
        let common = device.create_bind_group(&BindGroupDescriptor {
            label: Some("shadow parameters"),
            layout: &frame_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&sampler),
                },
            ],
        });
        let atlas = device.create_texture(&TextureDescriptor {
            label: Some("creator silhouette and blocker height"),
            size: Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: LEVELS,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: MASK,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let source = |view: &TextureView| {
            device.create_bind_group(&BindGroupDescriptor {
                label: Some("shadow footprint"),
                layout: &mask_layout,
                entries: &[BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(view),
                }],
            })
        };
        let filtered = source(&atlas.create_view(&Default::default()));
        let levels = (0..LEVELS)
            .map(|base_mip_level| {
                let view = atlas.create_view(&TextureViewDescriptor {
                    base_mip_level,
                    mip_level_count: Some(1),
                    ..Default::default()
                });
                let group = source(&view);
                (view, group)
            })
            .collect();
        let max = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Max,
        };
        let union = Some(BlendState {
            color: max,
            alpha: max,
        });
        let pipeline = |vertex,
                        fragment,
                        groups: &[Option<&BindGroupLayout>],
                        buffers: &[Option<VertexBufferLayout<'_>>],
                        format,
                        blend| {
            let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(fragment),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let stream = |array_stride, attributes| {
            Some(VertexBufferLayout {
                array_stride,
                attributes,
                step_mode: VertexStepMode::Vertex,
            })
        };
        let shared = Some(&frame_layout);
        let skinned = pipeline(
            "skinned",
            "silhouette",
            &[shared, Some(figure)],
            &[
                stream(12, &vertex_attr_array![0 => Float32x3]),
                stream(8, &vertex_attr_array![1 => Uint16x4]),
                stream(16, &vertex_attr_array![2 => Float32x4]),
            ],
            MASK,
            union,
        );
        let contact = pipeline("boot", "boot_shadow", &[shared], &[], MASK, union);
        let garment = pipeline(
            "garment",
            "silhouette",
            &[shared],
            &[stream(
                CLOTH_VERTEX_STRIDE,
                &vertex_attr_array![0 => Float32x4],
            )],
            MASK,
            union,
        );
        let procedural = pipeline(
            "procedural",
            "silhouette",
            &[shared],
            &[stream(28, &vertex_attr_array![0 => Float32x3])],
            MASK,
            union,
        );
        let reduce = pipeline(
            "full",
            "reduce",
            &[shared, Some(&mask_layout)],
            &[],
            MASK,
            None,
        );
        let composite = pipeline(
            "full",
            "composite",
            &[shared, Some(&mask_layout), Some(&scan_layout)],
            &[],
            SCENE_FORMAT,
            None,
        );
        Self {
            enabled: true,
            strength: 0.96,
            softness: 1.0,
            sun_edited: false,
            frame,
            common,
            skinned,
            garment,
            contact,
            procedural,
            reduce,
            composite,
            levels,
            filtered,
            scan_layout,
            scan: None,
        }
    }

    #[allow(clippy::too_many_arguments, reason = "mirrors shadow group inputs")]
    pub(super) fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        saved: &[wgpu::Texture; 2],
        camera: &CameraFrame,
        point: [f32; 3],
        light: &PbrLightSettings,
        models: &ModelStage,
        cloth: &ClothStage,
        bench: &capacity::Benchmark,
    ) {
        let pieces = std::iter::once(cloth).filter(|_| !bench.active()).chain(
            bench
                .actors
                .iter()
                .filter(|_| bench.active())
                .map(|actor| &actor.cloth),
        );
        self.draw_group(
            gpu,
            encoder,
            scene,
            saved,
            camera,
            point,
            light,
            models,
            if bench.active() { 10.4 } else { 4.3 },
            0.,
            std::iter::empty(),
            pieces,
            None,
        );
    }

    #[allow(clippy::too_many_arguments, reason = "borrows shadow casters")]
    pub(crate) fn draw_group<'a>(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        saved: &[wgpu::Texture; 2],
        camera: &CameraFrame,
        point: [f32; 3],
        light: &PbrLightSettings,
        models: &ModelStage,
        base: f32,
        elevation_span: f32,
        bases: impl Iterator<Item = [f32; 3]>,
        pieces: impl Iterator<Item = &'a ClothStage>,
        overlay: Option<&crate::overlay::Overlay>,
    ) {
        let [x, y, z] = light.key_direction();
        let shift = [-x / y, -z / y];
        // Keep the atlas world-aligned during orbit. Extend along the cast
        // direction far enough to include props up to three metres high.
        let [width, length] = shift.map(|s| base + 3.0 * s.abs());
        let texel = (width * length).sqrt() / SIDE as f32;
        let key = (light.key_intensity / 2.35).clamp(0.0, 1.0);
        let mut data = [0f32; 32 + CONTACTS * 4];
        data[..16].copy_from_slice(&camera.inverse_view_projection());
        data[16..19].copy_from_slice(&camera.eye);
        data[19] = elevation_span;
        // Snap the atlas origin to integer shadow-map texels in world space to eliminate
        // sub-texel shadow edge shimmering as combatants move.
        let step_x = (width / SIDE as f32).max(1e-4);
        let step_z = (length / SIDE as f32).max(1e-4);
        let origin_x = ((point[0] + 1.5 * shift[0]) / step_x).round() * step_x;
        let origin_z = ((point[2] + 1.5 * shift[1]) / step_z).round() * step_z;
        data[20..32].copy_from_slice(&[
            origin_x,
            origin_z,
            point[1],
            key,
            width,
            length,
            self.strength,
            self.softness,
            shift[0],
            shift[1],
            texel,
            if overlay.is_some() { 1.0 } else { 0.0 },
        ]);
        let contacts = if overlay.is_some() {
            models.contacts.len().min(CONTACTS)
        } else {
            0
        };
        for (dst, src) in data[32..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&models.contacts)
            .take(contacts)
        {
            dst.copy_from_slice(src);
        }
        // Quadrupeds and airborne poses can lack sole samples. Append a
        // support height for those figures without drawing a phantom boot.
        let missing = bases.filter(|[x, _, z]| {
            !models
                .contacts
                .iter()
                .take(contacts)
                .any(|p| (p[0] - x).powi(2) + (p[2] - z).powi(2) < 0.64)
        });
        for (dst, [x, y, z]) in data[32 + 4 * contacts..]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(missing)
        {
            dst.copy_from_slice(&[x, y, z, 1.]);
        }
        gpu.queue
            .write_buffer(&self.frame, 0, data.map(f32::to_le_bytes).as_flattened());

        // Background replaces the pair only on a resize.
        if self
            .scan
            .as_ref()
            .is_none_or(|(texture, _)| *texture != saved[0])
        {
            let views = saved.each_ref().map(|t| t.create_view(&Default::default()));
            self.scan = Some((
                saved[0].clone(),
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shadow receivers"),
                    layout: &self.scan_layout,
                    entries: &[0, 1].map(|binding| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(&views[binding as usize]),
                    }),
                }),
            ));
        }
        {
            let mut pass = render(encoder, &self.levels[0].0);
            pass.set_pipeline(&self.skinned);
            pass.set_bind_group(0, &self.common, &[]);
            models.draw_shadow(&mut pass);
            pass.set_pipeline(&self.garment);
            pass.set_bind_group(0, &self.common, &[]);
            for cloth in pieces {
                cloth.draw_shadow(&mut pass);
            }
            if let Some(overlay) = overlay {
                pass.set_pipeline(&self.procedural);
                pass.set_bind_group(0, &self.common, &[]);
                overlay.draw_shadow(&mut pass);
                if contacts > 0 {
                    pass.set_pipeline(&self.contact);
                    pass.set_bind_group(0, &self.common, &[]);
                    pass.draw(0..6, 0..contacts as u32);
                }
            }
        }
        for pair in self.levels.windows(2) {
            let mut pass = render(encoder, &pair[1].0);
            pass.set_pipeline(&self.reduce);
            pass.set_bind_group(0, &self.common, &[]);
            pass.set_bind_group(1, &pair[0].1, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some((_, scan)) = &self.scan {
            let mut pass = render(encoder, scene);
            pass.set_pipeline(&self.composite);
            pass.set_bind_group(0, &self.common, &[]);
            pass.set_bind_group(1, &self.filtered, &[]);
            pass.set_bind_group(2, scan, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn render<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("creator sun shadows"),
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
    })
}
