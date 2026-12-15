//! WebGPU NeDO cloth simulation & PBR fabric render stage (`cloth_sim.wgsl` + `cloth_render.wgsl`).
//!
//! Runs the entire NeDO physics + neural graph optimizer loop 100% on the GPU in one command
//! encoder per frame with zero CPU-GPU readbacks, then renders the GPU-resident vertex buffer
//! directly into the battle engine's linear-HDR scene, velocity, and depth targets using the
//! shared HDRI PBR environment.

use wgpu::util::DeviceExt;

use countersplat_render::camera::Mat4 as ViewMatrix;

use crate::camera::CameraFrame;
use crate::cloth_mesh::{
    BodyRigFrame, CONTACT_WORDS, ClothSimMesh, DEFAULT_CLEARANCE, DEFAULT_GAP, GarmentSpec,
    MAX_GARMENTS, NedoWeights, build_body_colliders, props::SLICES,
};
use crate::motion_blur::VELOCITY_FORMAT;
use crate::pbr::gpu::PbrEnvironment;
use crate::post::SCENE_FORMAT;
use crate::vfx_stage::DrawTargets;

const SIM_SHADER: &str = include_str!("cloth_sim.wgsl");
const RENDER_SHADER: &str = include_str!("cloth_render.wgsl");

/// Body simulation parameters, prop count/clearance and three vectors per slice.
const SIM_PARAMS_BYTES: u64 = 1456 + 16 + 48 * SLICES as u64;
/// `Camera` byte size (identical to `model_stage.rs`).
const CAMERA_BYTES: u64 = 160;
/// `ClothUniform` byte size (8 garments * 96 B).
const CLOTH_MAT_BYTES: u64 = (MAX_GARMENTS * 96) as u64;
/// `ClothVertex` stride in bytes (5 * vec4f, including previous draw position).
pub(crate) const CLOTH_VERTEX_STRIDE: u64 = 80;
/// Maximum reduction workgroups supported in `aux_f32` scratch (up to 64 * 256 = 16,384 verts).
const MAX_REDUCE_WGS: usize = 256;

/// Runtime simulation controls exposed to the Character Creator UI.
#[derive(Debug, Clone, Copy)]
pub struct ClothSimSettings {
    /// NeDO neural iterations per physics substep (2..12, default 6).
    pub iterations: u32,
    /// Physics substeps per animation frame (1..2, default 2).
    pub substeps: u32,
    /// Preserve elapsed frame time for the mixed-quality tabletop formation.
    pub gameplay: bool,
    /// Wind speed in m/s (0..18).
    pub wind_strength: f32,
    /// Wind compass direction in degrees (0 = +Z, 90 = +X).
    pub wind_azimuth_deg: f32,
    /// Procedural gust turbulence amplitude (0..1.2).
    pub wind_turbulence: f32,
    /// One-shot decaying gust impulse added by the "Wind Gust!" button.
    pub gust_impulse: f32,
    /// Gravity acceleration (m/s^2, default 9.81).
    pub gravity: f32,
    /// Velocity damping rate per second.
    pub damping_rate: f32,
    /// Collision distance from the posed surface, in metres.
    pub clearance: f32,
    /// Clearance from the currently rendered rigid prop, in metres.
    pub prop_gap: f32,
    /// Minimum separation between outer layers, in metres.
    pub layer_gap: f32,
    /// Fabric mass multiplier, changing acceleration under wind.
    pub weight: f32,
    /// Resistance to stretch and departure from the garment cut.
    pub stiffness: f32,
    /// Fractional change to free movement at hems.
    pub sway: f32,
    /// Pause cloth simulation while keeping rendering active.
    pub paused: bool,
}

impl Default for ClothSimSettings {
    fn default() -> Self {
        Self {
            iterations: 5,
            substeps: 2,
            gameplay: false,
            wind_strength: 3.4,
            wind_azimuth_deg: 30.0,
            wind_turbulence: 0.62,
            gust_impulse: 0.0,
            gravity: 9.81,
            damping_rate: 2.4,
            clearance: DEFAULT_CLEARANCE,
            prop_gap: 0.012,
            layer_gap: DEFAULT_GAP,
            weight: 0.65,
            stiffness: 0.55,
            sway: 1.45,
            paused: false,
        }
    }
}

#[derive(Clone)]
struct SimPipelines {
    predict: wgpu::ComputePipeline,
    energy_reduce: wgpu::ComputePipeline,
    gradient_scale: wgpu::ComputePipeline,
    nedo_encode: wgpu::ComputePipeline,
    nedo_graph: wgpu::ComputePipeline,
    nedo_scale_apply: wgpu::ComputePipeline,
    advance_predict: wgpu::ComputePipeline,
    advance: wgpu::ComputePipeline,
    belt_layers: wgpu::ComputePipeline,
    mantle_layer: wgpu::ComputePipeline,
    scarf_layer: wgpu::ComputePipeline,
    finalize_normals: wgpu::ComputePipeline,
    group0_layout: wgpu::BindGroupLayout,
    group1_layout: wgpu::BindGroupLayout,
}

struct ActiveClothGpu {
    mesh: ClothSimMesh,
    state_vec: wgpu::Buffer,
    render_verts: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    sim_group0: wgpu::BindGroup,
    sim_group1: wgpu::BindGroup,
    aux_f32: wgpu::Buffer,
    pins: Vec<[f32; 4]>,
    pin_bytes: Vec<u8>,
    prev_rig: Option<BodyRigFrame>,
}

/// GPU NeDO Cloth Simulator + PBR Fabric Renderer.
pub struct ClothStage {
    sim: SimPipelines,
    sim_params: wgpu::Buffer,
    weights_buf: Option<wgpu::Buffer>,
    initial_scale: f32,
    render_pipeline: wgpu::RenderPipeline,
    camera_buf: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    mat_layout: wgpu::BindGroupLayout,
    mat_buf: wgpu::Buffer,
    mat_group: wgpu::BindGroup,
    active: Option<ActiveClothGpu>,
    time_s: f32,
    settings: ClothSimSettings,
}

impl ClothStage {
    /// Initializes all 8 WebGPU NeDO compute pipelines and the PBR cloth render pipeline sharing
    /// `pbr` with [`crate::model_stage::ModelStage`].
    pub fn new(device: &wgpu::Device, pbr: &PbrEnvironment) -> Self {
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let group0_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nedo cloth sim group0"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, true),
            ],
        });
        let group1_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nedo cloth sim group1"),
            entries: &[
                storage(0, false),
                storage(1, false),
                storage(2, false),
                storage(3, false),
                storage(4, false),
            ],
        });
        let sim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nedo cloth sim shader"),
            source: wgpu::ShaderSource::Wgsl(SIM_SHADER.into()),
        });
        let sim_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nedo cloth sim layout"),
            bind_group_layouts: &[Some(&group0_layout), Some(&group1_layout)],
            immediate_size: 0,
        });
        let make_cp = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&sim_layout),
                module: &sim_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let sim = SimPipelines {
            predict: make_cp("cs_predict"),
            energy_reduce: make_cp("cs_energy_and_reduce"),
            gradient_scale: make_cp("cs_nedo_gradient_scale"),
            nedo_encode: make_cp("cs_nedo_encode"),
            nedo_graph: make_cp("cs_nedo_graph_update"),
            nedo_scale_apply: make_cp("cs_nedo_scale_and_apply"),
            advance_predict: make_cp("cs_advance_and_predict"),
            advance: make_cp("cs_advance_substep"),
            belt_layers: make_cp("cs_belt_layers"),
            mantle_layer: make_cp("cs_mantle_layer"),
            scarf_layer: make_cp("cs_scarf_layer"),
            finalize_normals: make_cp("cs_finalize_normals"),
            group0_layout,
            group1_layout,
        };
        let sim_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nedo cloth sim params"),
            size: SIM_PARAMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // PBR Cloth Render Pipeline (matches model.wgsl camera + PBR IBL bind group 0)
        let render_camera_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("cloth render camera pbr"),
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
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::Cube,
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
        let mat_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloth render materials"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloth render camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloth render camera"),
            layout: &render_camera_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: pbr.uniform_buffer().as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(pbr.cubemap_view()),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(pbr.sampler()),
                },
            ],
        });
        let (mat_buf, mat_group) = Self::materials(device, &mat_layout);
        let render_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cloth render shader"),
            source: wgpu::ShaderSource::Wgsl(RENDER_SHADER.into()),
        });
        let render_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cloth render layout"),
            bind_group_layouts: &[Some(&render_camera_layout), Some(&mat_layout)],
            immediate_size: 0,
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cloth pbr render"),
            layout: Some(&render_layout),
            vertex: wgpu::VertexState {
                module: &render_shader,
                entry_point: Some("vs_cloth"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: CLOTH_VERTEX_STRIDE,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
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
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 32,
                            shader_location: 2,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 48,
                            shader_location: 3,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 64,
                            shader_location: 4,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &render_shader,
                entry_point: Some("fs_cloth"),
                compilation_options: Default::default(),
                targets: &[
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
                ],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: countersplat_render::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            sim,
            sim_params,
            weights_buf: None,
            initial_scale: 1e-4,
            render_pipeline,
            camera_buf,
            camera_group,
            mat_layout,
            mat_buf,
            mat_group,
            active: None,
            time_s: 0.0,
            settings: ClothSimSettings::default(),
        }
    }

    fn materials(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let mat_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloth render materials"),
            size: CLOTH_MAT_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mat_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cloth render materials"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: mat_buf.as_entire_binding(),
            }],
        });

        (mat_buf, mat_group)
    }

    /// Only the benchmark wears one shared outfit with live material controls.
    /// Combatants share pipelines, weights and lighting but have independent dyes.
    pub fn battle_member(&self, device: &wgpu::Device) -> Self {
        let mut actor = self.crowd_member(device);
        (actor.mat_buf, actor.mat_group) = Self::materials(device, &self.mat_layout);
        actor
    }

    // Same outfit, camera, pipelines and neural weights. Every actor gets its
    // own mutable simulation buffers, parameters, history and draw vertices.
    pub fn crowd_member(&self, device: &wgpu::Device) -> Self {
        Self {
            sim: self.sim.clone(),
            sim_params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("crowd actor sim params"),
                size: SIM_PARAMS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            weights_buf: self.weights_buf.clone(),
            initial_scale: self.initial_scale,
            render_pipeline: self.render_pipeline.clone(),
            camera_buf: self.camera_buf.clone(),
            camera_group: self.camera_group.clone(),
            mat_layout: self.mat_layout.clone(),
            mat_buf: self.mat_buf.clone(),
            mat_group: self.mat_group.clone(),
            active: None,
            time_s: 0.0,
            settings: self.settings,
        }
    }

    /// Uploads the converted NeDO PyTorch weights (`nedo-2026-12-08.bin`) to the GPU.
    pub fn set_weights(&mut self, device: &wgpu::Device, weights: &NedoWeights) {
        self.initial_scale = weights.initial_scale;
        self.weights_buf = Some(
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("nedo weights fp16"),
                contents: &weights.gpu_bytes,
                usage: wgpu::BufferUsages::STORAGE,
            }),
        );
    }

    #[must_use]
    pub fn has_weights(&self) -> bool {
        self.weights_buf.is_some()
    }

    #[must_use]
    pub fn settings(&self) -> ClothSimSettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: ClothSimSettings) {
        self.settings = settings;
    }

    /// Triggers an immediate dramatic wind gust impulse across the cloth garments.
    pub fn trigger_gust(&mut self) {
        self.settings.gust_impulse = 11.0;
    }

    /// Rebuilds the batched GPU cloth mesh for `wardrobe` fitted to `rig`.
    pub fn rebuild_wardrobe(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wardrobe: &[GarmentSpec],
        rig: &BodyRigFrame,
    ) {
        let Some(weights_buf) = &self.weights_buf else {
            return;
        };
        let Some(mesh) = ClothSimMesh::build(wardrobe, rig) else {
            self.active = None;
            return;
        };
        let n = mesh.vertex_count as usize;
        let topo_bytes: Vec<u8> = mesh
            .mesh_topo
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let geom_bytes: Vec<u8> = mesh
            .mesh_geom
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mesh_topo_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nedo cloth topo"),
            contents: &topo_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let mesh_geom_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nedo cloth geom"),
            contents: &geom_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });

        // Initialize state_vec (10 * N vec4f): pos (0), inertial (3), candidate (4),
        // pin_targets (9).
        let mut init_state = vec![0.0_f32; (10 * n + CONTACT_WORDS) * 4];
        let pins = mesh.simulation_targets(rig, self.settings.clearance, self.settings.layer_gap);
        for (i, pos) in mesh.initial_positions.iter().enumerate() {
            for slot in [0usize, 2, 3, 4] {
                let off = (slot * n + i) * 4;
                init_state[off] = pos[0];
                init_state[off + 1] = pos[1];
                init_state[off + 2] = pos[2];
                init_state[off + 3] = 0.0;
            }
            let pin_off = (9 * n + i) * 4;
            init_state[pin_off..pin_off + 4].copy_from_slice(&pins[i]);
        }
        init_state[10 * n * 4..].copy_from_slice(pins[n..].as_flattened());
        let state_bytes: Vec<u8> = init_state.iter().flat_map(|v| v.to_le_bytes()).collect();
        let state_vec = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nedo cloth state"),
            contents: &state_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        // Activation buffer: 2 * 48 * N u32 (H0 and V in fp16 pairs).
        let act_fp16 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nedo cloth act fp16"),
            size: (2 * 48 * n * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        // Aux buffer: double-buffered log_scale ([0..3] read, [3..6] write) + reduction partials.
        let mut aux_init = vec![0.0_f32; 8 + 3 * MAX_REDUCE_WGS];
        let ln_s = self.initial_scale.max(1e-8).ln();
        aux_init[0] = ln_s;
        aux_init[1] = ln_s;
        aux_init[2] = ln_s;
        aux_init[3] = ln_s;
        aux_init[4] = ln_s;
        aux_init[5] = ln_s;
        let aux_bytes: Vec<u8> = aux_init.iter().flat_map(|v| v.to_le_bytes()).collect();
        let aux_f32 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nedo cloth aux"),
            contents: &aux_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let pool_i32 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nedo cloth pool"),
            size: 96 * 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let render_verts = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nedo cloth render verts"),
            size: (n as u64) * CLOTH_VERTEX_STRIDE,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let idx_bytes: Vec<u8> = mesh
            .indices
            .iter()
            .flat_map(|idx| idx.to_le_bytes())
            .collect();
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("nedo cloth indices"),
            contents: &idx_bytes,
            usage: wgpu::BufferUsages::INDEX,
        });

        let sim_group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nedo cloth sim group0"),
            layout: &self.sim.group0_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.sim_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: mesh_topo_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: mesh_geom_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: weights_buf.as_entire_binding(),
                },
            ],
        });
        let sim_group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nedo cloth sim group1"),
            layout: &self.sim.group1_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: state_vec.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: act_fp16.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: aux_f32.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: pool_i32.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: render_verts.as_entire_binding(),
                },
            ],
        });

        queue.write_buffer(&self.mat_buf, 0, &mesh.pack_material_uniform());
        self.active = Some(ActiveClothGpu {
            mesh,
            state_vec,
            render_verts,
            index_buffer,
            sim_group0,
            sim_group1,
            aux_f32,
            pins: Vec::new(),
            pin_bytes: Vec::new(),
            prev_rig: Some(*rig),
        });
    }

    /// Updates garment shading materials (colour, fabric preset) without resetting cloth motion!
    pub fn update_materials(&mut self, queue: &wgpu::Queue, wardrobe: &[GarmentSpec]) {
        let Some(active) = &mut self.active else {
            return;
        };
        let enabled: Vec<GarmentSpec> = wardrobe
            .iter()
            .filter(|g| g.enabled)
            .take(MAX_GARMENTS)
            .copied()
            .collect();
        if enabled.len() == active.mesh.garment_specs.len()
            && enabled
                .iter()
                .zip(&active.mesh.garment_specs)
                .all(|(a, b)| a.kind == b.kind)
        {
            active.mesh.garment_specs = enabled;
            queue.write_buffer(&self.mat_buf, 0, &active.mesh.pack_material_uniform());
        }
    }

    /// Updates camera uniform for the cloth PBR render pass.
    pub fn set_camera(
        &self,
        queue: &wgpu::Queue,
        camera: &CameraFrame,
        previous: &ViewMatrix,
        now_ms: f64,
    ) {
        let eye = [
            camera.eye[0],
            camera.eye[1],
            camera.eye[2],
            ((now_ms / 1000.0) % 3600.0) as f32,
        ];
        let size = [camera.width as f32, camera.height as f32, 1.0, 0.0];
        let vp = camera.view_projection();
        let mut bytes = [0_u8; CAMERA_BYTES as usize];
        for (idx, val) in vp
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .enumerate()
        {
            bytes[idx * 4..idx * 4 + 4].copy_from_slice(&val.to_le_bytes());
        }
        queue.write_buffer(&self.camera_buf, 0, &bytes);
    }

    /// Steps the GPU NeDO cloth solver in `encoder` with zero CPU readbacks.
    pub fn step(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        rig: &BodyRigFrame,
        frame_dt_s: f32,
        frame_corrections: Option<u32>,
    ) {
        let Some(active) = &mut self.active else {
            return;
        };
        let n = active.mesh.vertex_count;
        if n == 0 {
            return;
        }
        let dt_limit = if self.settings.gameplay {
            0.1
        } else {
            1.0 / 24.0
        };
        let clamped_dt = frame_dt_s.clamp(1.0 / 240.0, dt_limit);
        self.time_s += clamped_dt;
        // Decay one-shot gust impulse smoothly.
        self.settings.gust_impulse *= (-clamped_dt * 2.4).exp();
        if self.settings.gust_impulse < 0.02 {
            self.settings.gust_impulse = 0.0;
        }

        // Pin targets and the posed support grid share one buffer upload.
        active.mesh.fill_targets(
            rig,
            self.settings.clearance,
            self.settings.layer_gap,
            &mut active.pins,
        );
        // Reuse contiguous staging buffers instead of allocating and extending
        // the byte stream one float at a time on every actor's frame.
        active.pin_bytes.resize(active.pins.len() * 16, 0);
        for (dst, val) in active
            .pin_bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(active.pins.as_flattened())
        {
            *dst = val.to_le_bytes();
        }
        queue.write_buffer(&active.state_vec, (9 * n as u64) * 16, &active.pin_bytes);

        let substeps = self.settings.substeps.clamp(1, 3);
        let iterations = self.settings.iterations.clamp(1, 16);
        // The regular solver limits steps to 16.7 ms. In gameplay the
        // single-step outer actors would otherwise run at half speed at
        // 30 FPS. Split long frames into steps no greater than 33.3 ms.
        // Keep the same overall iteration budget whenever possible.
        let (substeps, iterations, sub_dt) = if self.settings.gameplay {
            let pieces = substeps.max((clamped_dt * 30.0).ceil() as u32);
            (
                pieces,
                (substeps * iterations).div_ceil(pieces),
                clamped_dt / pieces as f32,
            )
        } else {
            (
                substeps,
                iterations,
                (clamped_dt / substeps as f32).min(1.0 / 60.0),
            )
        };
        let (colliders, collider_count) = build_body_colliders(rig, active.prev_rig.as_ref());
        active.prev_rig = Some(*rig);

        let wg64 = n.div_ceil(64).min(MAX_REDUCE_WGS as u32);
        let az = self.settings.wind_azimuth_deg.to_radians();
        let total_wind = self.settings.wind_strength + self.settings.gust_impulse;
        let wind_vec = [
            az.sin() * total_wind,
            0.25 * self.settings.gust_impulse,
            az.cos() * total_wind,
        ];
        let damp_exp = (-self.settings.damping_rate * sub_dt).exp();

        let off = active.mesh.offsets;
        let mut params_bytes = [0_u8; SIM_PARAMS_BYTES as usize];
        let mut cursor = 0usize;
        {
            let mut push_u32 = |vals: &[u32]| {
                for v in vals {
                    params_bytes[cursor..cursor + 4].copy_from_slice(&v.to_le_bytes());
                    cursor += 4;
                }
            };
            push_u32(&[n, active.mesh.face_count, active.mesh.hinge_count, wg64]);
            push_u32(&[
                off.tri_ptr_off,
                off.tri_inc_off,
                off.faces_off,
                off.hinge_ptr_off,
            ]);
            push_u32(&[
                off.hinge_inc_off,
                off.hinges_off,
                off.nbr_ptr_off,
                off.nbr_ids_off,
            ]);
            push_u32(&[
                off.pin_meta_off,
                off.face_dm_off,
                off.hinge_weight_off,
                off.uv_mat_off,
            ]);
            push_u32(&[
                off.garment_phys_off,
                collider_count,
                active.mesh.cape_range[0],
                active.mesh.cape_range[1],
            ]);
        }
        {
            let mut push_f32 = |vals: &[f32]| {
                for v in vals {
                    params_bytes[cursor..cursor + 4].copy_from_slice(&v.to_le_bytes());
                    cursor += 4;
                }
            };
            push_f32(&[sub_dt, self.settings.gravity, damp_exp, rig.floor_y]);
            push_f32(&[self.settings.clearance, 420.0, 0.65, 0.018 * sub_dt]);
            push_f32(&[wind_vec[0], wind_vec[1], wind_vec[2], self.time_s]);
            // wind_gust_amp, max_step_disp (8 mm/iter for responsive turns & sprints), max_log_scale
            // (-5.4), min_log_scale
            push_f32(&[self.settings.wind_turbulence, 0.008, -5.4, -14.0]);
            push_f32(&[
                rig.forward[0],
                rig.forward[1],
                rig.forward[2],
                self.settings.layer_gap,
            ]);
            push_f32(&[
                self.settings.weight,
                self.settings.stiffness,
                self.settings.sway,
                rig.height_m,
            ]);
            for cap in &colliders {
                push_f32(&[cap.a_now[0], cap.a_now[1], cap.a_now[2], cap.radius]);
                push_f32(&[cap.b_now[0], cap.b_now[1], cap.b_now[2], cap.active]);
                push_f32(&[cap.a_prev[0], cap.a_prev[1], cap.a_prev[2], 0.0]);
                push_f32(&[cap.b_prev[0], cap.b_prev[1], cap.b_prev[2], 0.0]);
            }
            push_f32(&[rig.prop.count as f32, self.settings.prop_gap, 0.0, 0.0]);
            for section in &rig.prop.slices {
                push_f32(section.as_flattened());
            }
        }
        debug_assert_eq!(cursor, SIM_PARAMS_BYTES as usize);
        queue.write_buffer(&self.sim_params, 0, &params_bytes);

        if self.settings.paused {
            // Still compute normals so the cloth stays visible when paused.
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("nedo cloth normals paused"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &active.sim_group0, &[]);
            pass.set_bind_group(1, &active.sim_group1, &[]);
            pass.set_pipeline(&self.sim.finalize_normals);
            pass.dispatch_workgroups(wg64, 1, 1);
            return;
        }

        // Reset log_scale gently at frame start if needed is NOT desired — NeDO carries history!
        // Keep everything in a single compute pass for minimal WebGPU command overhead!
        let _ = &active.aux_f32;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("nedo cloth step"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &active.sim_group0, &[]);
        pass.set_bind_group(1, &active.sim_group1, &[]);

        let wg_tile4 = n.div_ceil(4);
        let wg96 = n.div_ceil(96);

        pass.set_pipeline(&self.sim.predict);
        pass.dispatch_workgroups(wg64, 1, 1);

        for sub in 0..substeps {
            // A paced party member can take a prediction-only frame. The
            // predictor initializes every candidate, including contacts.
            // Apply any budgeted neural correction on the final substep.
            // Always advance, resolve the layers and rebuild normals below.
            let corrections = match frame_corrections {
                None => iterations,
                Some(count) if sub + 1 == substeps => count,
                Some(_) => 0,
            };
            for _iter in 0..corrections {
                pass.set_pipeline(&self.sim.energy_reduce);
                pass.dispatch_workgroups(wg64, 1, 1);

                pass.set_pipeline(&self.sim.gradient_scale);
                pass.dispatch_workgroups(1, 1, 1);

                pass.set_pipeline(&self.sim.nedo_encode);
                pass.dispatch_workgroups(wg_tile4, 1, 1);

                pass.set_pipeline(&self.sim.nedo_graph);
                pass.dispatch_workgroups(wg_tile4, 1, 1);

                pass.set_pipeline(&self.sim.nedo_scale_apply);
                pass.dispatch_workgroups(wg96, 1, 1);
            }

            if sub + 1 < substeps {
                pass.set_pipeline(&self.sim.advance_predict);
                pass.dispatch_workgroups(wg64, 1, 1);
            } else {
                pass.set_pipeline(&self.sim.advance);
                pass.dispatch_workgroups(wg64, 1, 1);
            }
        }

        // Each dispatch reads only previously resolved layers, never
        // positions another workgroup could be writing simultaneously.
        let enabled = |kind| {
            active
                .mesh
                .garment_specs
                .iter()
                .any(|spec| spec.kind == kind)
        };
        use crate::cloth_mesh::GarmentKind;
        if enabled(GarmentKind::Tabard) {
            pass.set_pipeline(&self.sim.belt_layers);
            pass.dispatch_workgroups(wg64, 1, 1);
        }
        if enabled(GarmentKind::Mantle) {
            pass.set_pipeline(&self.sim.mantle_layer);
            pass.dispatch_workgroups(wg64, 1, 1);
        }
        if enabled(GarmentKind::Scarf) {
            pass.set_pipeline(&self.sim.scarf_layer);
            pass.dispatch_workgroups(wg64, 1, 1);
        }
        pass.set_pipeline(&self.sim.finalize_normals);
        pass.dispatch_workgroups(wg64, 1, 1);
    }

    /// Reuse the positions produced by this frame's final cloth compute pass.
    pub(crate) fn draw_shadow(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(active) = &self.active
            && !active.mesh.indices.is_empty()
        {
            pass.set_vertex_buffer(0, active.render_verts.slice(..));
            pass.set_index_buffer(active.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..active.mesh.indices.len() as u32, 0, 0..1);
        }
    }

    /// Draws the GPU-simulated cloth into the battle engine's linear-HDR scene, velocity, and
    /// depth targets.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, targets: &DrawTargets<'_>) {
        self.draw_group(encoder, targets, std::iter::once(self));
    }

    /// One render pass for actors sharing the camera and lighting.
    /// Simulation, history and vertex data are still private to each actor.
    pub fn draw_group<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DrawTargets<'_>,
        actors: impl Iterator<Item = &'a Self>,
    ) {
        let mut garments = actors
            .filter_map(|c| c.active.as_ref().map(|a| (a, &c.mat_group)))
            .filter(|(a, _)| !a.mesh.indices.is_empty())
            .peekable();
        if garments.peek().is_none() {
            return;
        }
        let kept = wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("nedo cloth pbr draw"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: targets.colour,
                    depth_slice: None,
                    resolve_target: None,
                    ops: kept,
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: targets.velocity,
                    depth_slice: None,
                    resolve_target: None,
                    ops: kept,
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: targets.depth,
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
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &self.camera_group, &[]);
        for (active, materials) in garments {
            pass.set_bind_group(1, materials, &[]);
            pass.set_vertex_buffer(0, active.render_verts.slice(..));
            pass.set_index_buffer(active.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..active.mesh.indices.len() as u32, 0, 0..1);
        }
    }

    /// Active cloth vertex & triangle counts for live performance telemetry.
    #[must_use]
    pub fn stats(&self) -> (u32, u32) {
        self.active
            .as_ref()
            .map_or((0, 0), |a| (a.mesh.vertex_count, a.mesh.face_count))
    }
}
