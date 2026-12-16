//! HDR height fog, ground mist, world-space dust and line-of-sight fog of war.
//!
//! Uniform packing and visibility easing run in native tests.
//! GPU textures and render pipelines live under `cfg(target_arch = "wasm32")`.

use crate::pbr::PbrLightSettings;
use crate::wire::{GridView, VIS_EXPLORED, VIS_UNEXPLORED, VIS_VISIBLE, VisibilityView};

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod spill;

const ATMOSPHERE_PREFIX: usize = 288;
/// Two matrices, ten vec4 uniforms and four pairs of light vectors.
pub const ATMO_UNIFORM_BYTES: u64 = (ATMOSPHERE_PREFIX + 128) as u64;
/// Number of 3D world-space dust motes instanced in the volume around the camera focus point.
pub const DUST_INSTANCE_COUNT: u32 = 384;

/// Runtime tuning for height fog, ground mist, 3D world-space dust, and line-of-sight Fog of War.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtmosphereSettings {
    /// A smaller dust volume and shorter mist ramp for character portraits.
    pub portrait: bool,
    /// Exponential aerial height fog density (`0.0` off .. `0.08` dense; tasteful default `0.016`).
    pub fog_density: f32,
    /// Vertical decay rate above `floor_y_m` (`m^-1`, higher keeps fog closer to the ground).
    pub fog_height_falloff: f32,
    /// Clear foreground distance in metres before aerial fog ramps in (keeps characters crisp).
    pub fog_start_m: f32,
    /// Low-lying animated 3D FBM mist hugging the floor (`0.0` off .. `1.0` rich mist).
    pub fog_mist_amount: f32,
    /// Directional Henyey-Greenstein sun in-scattering strength (`0.0` .. `1.2`).
    pub fog_sun_scatter: f32,
    /// Ambient fog colour in linear RGB.
    pub fog_colour: [f32; 3],
    /// 3D world-space floating dust mote intensity (`0.0` off .. `1.5`).
    pub dust_amount: f32,
    /// Multiplier on world-space dust mote size (`0.4` .. `2.0`).
    pub dust_size: f32,
    /// Multiplier on dust drift speed (`0.0` .. `2.5`).
    pub dust_speed: f32,
    /// Wind XZ drift direction shared by mist and dust.
    pub wind_xz: [f32; 2],
    /// Dimming/shroud depth for explored squares outside live line-of-sight (`0.0` .. `1.0`).
    pub fow_shroud: f32,
    /// Shroud opacity for completely unexplored squares (`0.0` .. `1.0`).
    pub fow_unexplored: f32,
    /// Subtle drifting mist intensity along the active line-of-sight boundary (`0.0` .. `1.0`).
    pub fow_rim_mist: f32,
}

impl Default for AtmosphereSettings {
    fn default() -> Self {
        Self {
            portrait: false,
            fog_density: 0.006,
            fog_height_falloff: 0.45,
            fog_start_m: 8.0,
            fog_mist_amount: 0.10,
            fog_sun_scatter: 0.55,
            fog_colour: [0.24, 0.29, 0.38],
            dust_amount: 0.52,
            dust_size: 1.0,
            dust_speed: 1.0,
            wind_xz: [0.85, 0.52],
            fow_shroud: 0.72,
            fow_unexplored: 0.92,
            fow_rim_mist: 0.45,
        }
    }
}

/// Spatial mapping of the server's Fog-of-War visibility grid onto world XZ coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FowGridMapping {
    pub origin_x: f32,
    pub origin_z: f32,
    pub inv_width_m: f32,
    pub inv_depth_m: f32,
    pub enabled: bool,
}

impl Default for FowGridMapping {
    fn default() -> Self {
        Self {
            origin_x: 0.0,
            origin_z: 0.0,
            inv_width_m: 1.0,
            inv_depth_m: 1.0,
            enabled: false,
        }
    }
}

impl FowGridMapping {
    /// Builds the world-to-UV mapping from a battle [`GridView`].
    #[must_use]
    pub fn from_grid(grid: &GridView, enabled: bool) -> Self {
        let width_m = (f32::from(grid.cols) * grid.square_m).max(1e-3);
        let depth_m = (f32::from(grid.rows) * grid.square_m).max(1e-3);
        Self {
            origin_x: grid.origin_m[0],
            origin_z: grid.origin_m[2],
            inv_width_m: 1.0 / width_m,
            inv_depth_m: 1.0 / depth_m,
            enabled,
        }
    }
}

/// Smoothly eases the GPU's `R8Unorm` fog-of-war texels toward `target` so vision boundaries glide
/// cleanly across frames instead of snapping when a character steps into a new square.
pub fn step_fow_blend(current: &mut Vec<f32>, target: &[u8], dt_s: f32, out_u8: &mut Vec<u8>) {
    if current.len() != target.len() {
        current.clear();
        current.extend(target.iter().map(|&v| f32::from(v)));
    } else {
        let rate = 1.0 - (-dt_s.clamp(0.0, 0.25) * 10.0).exp();
        for (cur, &tgt) in current.iter_mut().zip(target) {
            let goal = f32::from(tgt);
            *cur += (goal - *cur) * rate;
            if (goal - *cur).abs() < 0.35 {
                *cur = goal;
            }
        }
    }
    out_u8.clear();
    out_u8.extend(current.iter().map(|&v| v.round().clamp(0.0, 255.0) as u8));
}

/// Generates a circular demonstration Line-of-Sight visibility grid centered around the hero for
/// previewing the League-of-Legends Fog-of-War shroud in the Character Creator.
#[must_use]
pub fn demo_los_visibility(center: [f32; 3], radius_m: f32) -> (VisibilityView, FowGridMapping) {
    let cols: u16 = 24;
    let rows: u16 = 24;
    let cell_m = 0.85_f32;
    let half_w = f32::from(cols) * cell_m * 0.5;
    let half_d = f32::from(rows) * cell_m * 0.5;
    let origin_x = center[0] - half_w;
    let origin_z = center[2] - half_d;
    let mut cells = vec![VIS_UNEXPLORED; usize::from(cols) * usize::from(rows)];
    for row in 0..rows {
        for col in 0..cols {
            let wx = origin_x + (f32::from(col) + 0.5) * cell_m;
            let wz = origin_z + (f32::from(row) + 0.5) * cell_m;
            let dx = wx - center[0];
            let dz = wz - center[2];
            let dist = dx.hypot(dz);
            // A pillar shadow at (+X, -Z) shows the edge of the visibility cone.
            let in_pillar_shadow =
                dist > 1.8 && dx > 0.75 && dz < -0.35 && (dz / dx.max(0.1)).abs() < 1.35;
            let idx = usize::from(row) * usize::from(cols) + usize::from(col);
            cells[idx] = if dist <= radius_m && !in_pillar_shadow {
                VIS_VISIBLE
            } else if dist <= radius_m * 1.65 {
                VIS_EXPLORED
            } else {
                VIS_UNEXPLORED
            };
        }
    }
    let mapping = FowGridMapping {
        origin_x,
        origin_z,
        inv_width_m: 1.0 / (f32::from(cols) * cell_m),
        inv_depth_m: 1.0 / (f32::from(rows) * cell_m),
        enabled: true,
    };
    (VisibilityView { cols, rows, cells }, mapping)
}

/// Packs the `Atmo` uniform buffer consumed by `atmosphere.wgsl`.
#[allow(clippy::too_many_arguments, reason = "matches GPU uniform layout")]
#[must_use]
pub fn pack_atmosphere_uniform(
    inv_vp: &[f32; 16],
    vp: &[f32; 16],
    eye: [f32; 3],
    focus: [f32; 3],
    floor_y_m: f32,
    seconds: f32,
    aspect: f32,
    pbr: &PbrLightSettings,
    settings: &AtmosphereSettings,
    fow: &FowGridMapping,
) -> [u8; ATMO_UNIFORM_BYTES as usize] {
    let mut bytes = [0_u8; ATMO_UNIFORM_BYTES as usize];
    let mut offset = 0;
    let mut push = |vals: &[f32]| {
        for v in vals {
            bytes[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
    };
    let sun_dir = pbr.key_direction();
    push(inv_vp);
    push(vp);
    push(&[eye[0], eye[1], eye[2], seconds]);
    push(&[
        focus[0],
        focus[1],
        focus[2],
        settings.dust_amount.clamp(0.0, 2.0),
    ]);
    push(&[
        sun_dir[0],
        sun_dir[1],
        sun_dir[2],
        settings.fog_sun_scatter.clamp(0.0, 2.0),
    ]);
    push(&[
        pbr.key_colour[0] * (0.45 + 0.25 * pbr.key_intensity.clamp(0.0, 4.0)),
        pbr.key_colour[1] * (0.45 + 0.25 * pbr.key_intensity.clamp(0.0, 4.0)),
        pbr.key_colour[2] * (0.45 + 0.25 * pbr.key_intensity.clamp(0.0, 4.0)),
        settings.dust_speed.clamp(0.0, 3.0),
    ]);
    push(&[
        settings.fog_colour[0],
        settings.fog_colour[1],
        settings.fog_colour[2],
        settings.fog_density.clamp(0.0, 0.25),
    ]);
    push(&[
        floor_y_m,
        settings.fog_height_falloff.clamp(0.02, 4.0),
        settings.fog_start_m.max(0.0),
        settings.fog_mist_amount.clamp(0.0, 1.5),
    ]);
    push(&[fow.origin_x, fow.origin_z, fow.inv_width_m, fow.inv_depth_m]);
    push(&[
        if fow.enabled { 1.0 } else { 0.0 },
        settings.fow_shroud.clamp(0.0, 1.0),
        settings.fow_unexplored.clamp(0.0, 1.0),
        settings.fow_rim_mist.clamp(0.0, 1.0),
    ]);
    push(&[
        settings.wind_xz[0],
        settings.wind_xz[1],
        settings.dust_size.clamp(0.3, 3.0),
        aspect.max(0.1),
    ]);
    push(if settings.portrait {
        &[5.8, 3.1, 5.8, 1.0]
    } else {
        &[13.0, 4.6, 13.0, 0.0]
    });
    debug_assert_eq!(offset, ATMOSPHERE_PREFIX);
    bytes
}

#[cfg(target_arch = "wasm32")]
pub mod gpu {
    use crate::camera::CameraFrame;
    use crate::pbr::PbrLightSettings;
    use crate::post::SCENE_FORMAT;
    use crate::wire::VisibilityView;

    use super::{
        ATMO_UNIFORM_BYTES, AtmosphereSettings, DUST_INSTANCE_COUNT, FowGridMapping,
        pack_atmosphere_uniform, step_fow_blend,
    };

    const SHADER: &str = include_str!("atmosphere.wgsl");

    struct CachedBindGroup {
        copy_view: wgpu::TextureView,
        depth_view: wgpu::TextureView,
        fow_view: wgpu::TextureView,
        group: wgpu::BindGroup,
    }

    /// GPU stage rendering Volumetric Height Fog, League-of-Legends Fog of War, and 3D Dust Motes
    /// directly onto the linear-HDR scene buffer (`SCENE_FORMAT`) before ACES grading.
    pub struct AtmosphereStage {
        uniform: wgpu::Buffer,
        sampler: wgpu::Sampler,
        bind_layout: wgpu::BindGroupLayout,
        atmo_pipeline: wgpu::RenderPipeline,
        dust_pipeline: wgpu::RenderPipeline,
        scene_copy: Option<(wgpu::Texture, wgpu::TextureView, [u32; 2])>,
        bind_group: Option<CachedBindGroup>,
        fow_tex: wgpu::Texture,
        fow_view: wgpu::TextureView,
        fow_size: [u32; 2],
        fow_target: Vec<u8>,
        fow_smooth: Vec<f32>,
        fow_upload: Vec<u8>,
        fow_mapping: FowGridMapping,
        settings: AtmosphereSettings,
    }

    impl AtmosphereStage {
        pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("battlefield atmosphere"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("battlefield atmosphere uniform"),
                size: ATMO_UNIFORM_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("battlefield atmosphere sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            });
            let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("battlefield atmosphere layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("battlefield atmosphere pipeline layout"),
                bind_group_layouts: &[Some(&bind_layout)],
                immediate_size: 0,
            });
            let atmo_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("battlefield height fog & fow"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_atmo"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_atmosphere"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            let dust_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("battlefield 3d dust"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_dust"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_dust"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent::OVER,
                        }),
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            let (fow_tex, fow_view) = create_fow_texture(device, queue, 1, 1, &[255]);
            Self {
                uniform,
                sampler,
                bind_layout,
                atmo_pipeline,
                dust_pipeline,
                scene_copy: None,
                bind_group: None,
                fow_tex,
                fow_view,
                fow_size: [1, 1],
                fow_target: vec![255],
                fow_smooth: vec![255.0],
                fow_upload: vec![255],
                fow_mapping: FowGridMapping::default(),
                settings: AtmosphereSettings::default(),
            }
        }

        #[must_use]
        pub fn settings(&self) -> AtmosphereSettings {
            self.settings
        }

        pub fn set_settings(&mut self, settings: AtmosphereSettings) {
            self.settings = settings;
        }

        /// Updates the target server-authoritative Fog-of-War visibility grid.
        pub fn set_visibility(
            &mut self,
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            visibility: Option<&VisibilityView>,
            mapping: FowGridMapping,
        ) {
            let Some(vis) = visibility else {
                self.fow_mapping.enabled = false;
                return;
            };
            let w = u32::from(vis.cols).max(1);
            let h = u32::from(vis.rows).max(1);
            if vis.cells.len() != (w * h) as usize {
                self.fow_mapping.enabled = false;
                return;
            }
            self.fow_mapping = mapping;
            if self.fow_size != [w, h] {
                let (tex, view) = create_fow_texture(device, queue, w, h, &vis.cells);
                self.fow_tex = tex;
                self.fow_view = view;
                self.bind_group = None;
                self.fow_size = [w, h];
                self.fow_target = vis.cells.clone();
                self.fow_smooth = vis.cells.iter().map(|&v| f32::from(v)).collect();
                self.fow_upload = vis.cells.clone();
            } else {
                self.fow_target.clone_from(&vis.cells);
            }
        }

        /// Copies `scene` and draws volumetric height fog, Fog of War, and 3D world-space dust
        /// directly back into `scene`.
        #[allow(clippy::too_many_arguments, reason = "borrows GPU pass inputs")]
        pub(crate) fn draw(
            &mut self,
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            encoder: &mut wgpu::CommandEncoder,
            scene: &wgpu::TextureView,
            depth: &wgpu::TextureView,
            camera: &CameraFrame,
            focus: [f32; 3],
            floor_y_m: f32,
            seconds: f32,
            dt_s: f32,
            pbr: &PbrLightSettings,
            lights: super::spill::Lights,
            tabletop: bool,
        ) {
            let needs_atmo = lights.active()
                || self.settings.fog_density > 1e-4
                || self.settings.fog_mist_amount > 1e-4
                || self.fow_mapping.enabled;
            let needs_dust = self.settings.dust_amount > 1e-4;
            if !needs_atmo && !needs_dust {
                return;
            }

            // Smoothly ease the Fog-of-War texture toward the latest server visibility grid.
            if self.fow_mapping.enabled && !self.fow_target.is_empty() {
                step_fow_blend(
                    &mut self.fow_smooth,
                    &self.fow_target,
                    dt_s,
                    &mut self.fow_upload,
                );
                upload_fow_bytes(
                    queue,
                    &self.fow_tex,
                    self.fow_size[0],
                    self.fow_size[1],
                    &self.fow_upload,
                );
            }

            let extent = scene.texture().size();
            let size = [extent.width.max(1), extent.height.max(1)];
            if self
                .scene_copy
                .as_ref()
                .is_none_or(|(_, _, cur)| *cur != size)
            {
                let tex = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("battlefield atmosphere scene copy"),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: SCENE_FORMAT,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let view = tex.create_view(&Default::default());
                self.scene_copy = Some((tex, view, size));
                self.bind_group = None;
            }
            let Some((copy_tex, copy_view, _)) = &self.scene_copy else {
                return;
            };

            let vp = camera.view_projection();
            let inv_vp = camera.inverse_view_projection();
            let aspect = size[0] as f32 / size[1] as f32;
            let mut bytes = pack_atmosphere_uniform(
                &inv_vp,
                &vp,
                camera.eye,
                focus,
                floor_y_m,
                seconds,
                aspect,
                pbr,
                &self.settings,
                &self.fow_mapping,
            );
            if tabletop {
                bytes[super::ATMOSPHERE_PREFIX - 4..super::ATMOSPHERE_PREFIX]
                    .copy_from_slice(&2.0_f32.to_le_bytes());
            }
            lights.pack(&mut bytes[super::ATMOSPHERE_PREFIX..]);
            queue.write_buffer(&self.uniform, 0, &bytes);

            if self.bind_group.as_ref().is_none_or(|cached| {
                &cached.copy_view != copy_view
                    || &cached.depth_view != depth
                    || cached.fow_view != self.fow_view
            }) {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("battlefield atmosphere group"),
                    layout: &self.bind_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.uniform.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(copy_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&self.fow_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                self.bind_group = Some(CachedBindGroup {
                    copy_view: copy_view.clone(),
                    depth_view: depth.clone(),
                    fow_view: self.fow_view.clone(),
                    group,
                });
            }
            let Some(cached) = &self.bind_group else {
                return;
            };
            let bind_group = &cached.group;

            if needs_atmo {
                encoder.copy_texture_to_texture(
                    scene.texture().as_image_copy(),
                    copy_tex.as_image_copy(),
                    wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("battlefield height fog & fow"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.atmo_pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                pass.draw(0..3, 0..1);
            }

            if needs_dust {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("battlefield 3d dust"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.dust_pipeline);
                pass.set_bind_group(0, bind_group, &[]);
                let count = if self.settings.portrait {
                    3 * DUST_INSTANCE_COUNT
                } else {
                    DUST_INSTANCE_COUNT
                };
                pass.draw(0..6, 0..count);
            }
        }
    }

    fn create_fow_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("battlefield fow visibility"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        upload_fow_bytes(queue, &tex, width, height, bytes);
        let view = tex.create_view(&Default::default());
        (tex, view)
    }

    fn upload_fow_bytes(
        queue: &wgpu::Queue,
        tex: &wgpu::Texture,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) {
        // WebGPU write_texture allows unpadded single-row writes, and pads multi-row writes to 256.
        let aligned = (width as usize).div_ceil(256) * 256;
        if height <= 1 || aligned == width as usize {
            queue.write_texture(
                tex.as_image_copy(),
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            return;
        }
        let mut padded = vec![0u8; aligned * height as usize];
        for row in 0..height as usize {
            let src = row * width as usize;
            let dst = row * aligned;
            padded[dst..dst + width as usize].copy_from_slice(&bytes[src..src + width as usize]);
        }
        queue.write_texture(
            tex.as_image_copy(),
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(aligned as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atmosphere_uniform_packs_exact_byte_size() {
        let id = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        let bytes = pack_atmosphere_uniform(
            &id,
            &id,
            [0.0, 2.0, 4.0],
            [0.0, 1.0, 0.0],
            0.0,
            1.5,
            16.0 / 9.0,
            &PbrLightSettings::default(),
            &AtmosphereSettings::default(),
            &FowGridMapping::default(),
        );
        assert_eq!(bytes.len(), ATMO_UNIFORM_BYTES as usize);
    }

    #[test]
    fn fow_blend_glides_smoothly_and_converges() {
        let mut cur = vec![0.0, 255.0];
        let mut out = Vec::new();
        step_fow_blend(&mut cur, &[255, 128], 0.05, &mut out);
        assert!(out[0] > 50 && out[0] < 200, "smooth rise: {:?}", out);
        assert!(out[1] > 140 && out[1] < 245, "smooth dim: {:?}", out);
        for _ in 0..30 {
            step_fow_blend(&mut cur, &[255, 128], 0.05, &mut out);
        }
        assert_eq!(out, vec![255, 128]);
    }

    #[test]
    fn demo_los_visibility_produces_visible_explored_and_unexplored_cells() {
        let (vis, mapping) = demo_los_visibility([0.0, 0.0, 0.0], 3.8);
        assert!(mapping.enabled);
        assert_eq!(
            vis.cells.len(),
            usize::from(vis.cols) * usize::from(vis.rows)
        );
        assert!(vis.cells.contains(&VIS_VISIBLE));
        assert!(vis.cells.contains(&VIS_EXPLORED));
        assert!(vis.cells.contains(&VIS_UNEXPLORED));
    }
}
