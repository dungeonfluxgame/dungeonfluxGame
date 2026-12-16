//! WebGPU render pipelines, anti-aliased MSAA layer, PBR environment lighting, camera uniform,
//! and main/shadow draw passes for [`super::ModelStage`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use wasm_bindgen_futures::spawn_local;
use wgpu::util::DeviceExt;

use countersplat_render::camera::Mat4 as ViewMatrix;
use countersplat_render::env::Cubemap;
use df_rig::{IkBackend, Mat4};

use crate::aa::{
    self, AaMode, LAYER_CLEAR, LAYER_COLOUR, LAYER_DEPTH, LAYER_RESOLVED, LayerKind, LayerTarget,
};
use crate::camera::CameraFrame;
use crate::motion_blur::VELOCITY_FORMAT;
use crate::pbr::PbrLightSettings;
use crate::pbr::gpu::PbrEnvironment;
use crate::post::SCENE_FORMAT;
use crate::vfx_stage::DrawTargets;

use super::loader::{Inbox, load_shared, load_weapon_manifest};
use super::{
    ANISOTROPY, CAMERA_BYTES, ClosedSkinGpu, FIGURE_BYTES, LAYER_SHADER, ModelStage, SHADER, Slot,
    WeaponSlot,
};

/// Whether the browser accepted the figures' pipeline. Until it has, no figure is drawn as its
/// model: drawing with an invalid pipeline invalidates the whole frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PipelineCheck {
    Pending,
    Valid,
    Invalid,
}

/// The anti-aliased figures' pipelines (`aa`): shaded into the four-sample layer, their depth and
/// velocity one sample a pixel, and the resolved layer laid over the scene.
pub(super) struct AaPipelines {
    pub(super) layer: wgpu::RenderPipeline,
    pub(super) motion: wgpu::RenderPipeline,
    pub(super) composite: wgpu::RenderPipeline,
    pub(super) scene_depth_layout: wgpu::BindGroupLayout,
    pub(super) composite_layout: wgpu::BindGroupLayout,
}

/// The figures' layer at one size (`aa::LAYER_COLOUR`, `LAYER_DEPTH`, `LAYER_RESOLVED`).
pub(super) struct Layer {
    pub(super) size: [u32; 2],
    pub(super) scene_depth: wgpu::TextureView,
    pub(super) colour: wgpu::TextureView,
    pub(super) depth: wgpu::TextureView,
    pub(super) resolved: wgpu::TextureView,
    pub(super) composite_group: wgpu::BindGroup,
    pub(super) scene_depth_group: wgpu::BindGroup,
}

/// Creates a 320-byte `Figure` uniform buffer and its `(uniform, joints)` bind group shared by
/// skinned character instances and rigid weapon attachments.
pub(super) fn create_figure_binding(
    device: &wgpu::Device,
    figure_layout: &wgpu::BindGroupLayout,
    joints: &wgpu::Buffer,
    uniform_label: &str,
    group_label: &str,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(uniform_label),
        size: FIGURE_BYTES,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(group_label),
        layout: figure_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: joints.as_entire_binding(),
            },
        ],
    });
    (uniform, group)
}

fn draw_shadow_mesh(
    pass: &mut wgpu::RenderPass<'_>,
    group: &wgpu::BindGroup,
    vertices: &[wgpu::Buffer; 6],
    closed: Option<&ClosedSkinGpu>,
    indices: &wgpu::Buffer,
    index_count: u32,
) {
    pass.set_bind_group(1, group, &[]);
    for (slot, stream) in [0, 4, 5].into_iter().enumerate() {
        pass.set_vertex_buffer(slot as u32, vertices[stream].slice(..));
    }
    if let Some(closed) = closed {
        pass.set_vertex_buffer(0, closed.positions.slice(..));
    }
    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..index_count, 0, 0..1);
}

fn draw_skinned_mesh(
    pass: &mut wgpu::RenderPass<'_>,
    pictures: &wgpu::BindGroup,
    group: &wgpu::BindGroup,
    vertices: &[wgpu::Buffer; 6],
    closed: Option<&ClosedSkinGpu>,
    indices: &wgpu::Buffer,
    index_count: u32,
) {
    pass.set_bind_group(1, pictures, &[]);
    pass.set_bind_group(2, group, &[]);
    for (slot, buffer) in vertices.iter().enumerate() {
        pass.set_vertex_buffer(slot as u32, buffer.slice(..));
    }
    if let Some(closed) = closed {
        pass.set_vertex_buffer(0, closed.positions.slice(..));
        pass.set_vertex_buffer(1, closed.normals.slice(..));
    }
    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..index_count, 0, 0..1);
}

impl ModelStage {
    /// The stage, starting to read the manifest, the conventions and the clips.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::with_previews(device, queue, false)
    }

    pub fn with_previews(device: &wgpu::Device, queue: &wgpu::Queue, previews: bool) -> Self {
        let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let pbr = PbrEnvironment::new(device, queue);
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield models camera"),
            entries: &[
                buffer(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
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
        let picture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield model pictures"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let figure_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield model figure"),
            entries: &[
                buffer(
                    0,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer(
                    1,
                    wgpu::ShaderStages::VERTEX,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
            ],
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield models camera"),
            size: CAMERA_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield models camera"),
            layout: &camera_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("battlefield model pictures"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: ANISOTROPY,
            ..Default::default()
        });
        // The browser checks the shader itself and may refuse what naga accepted; its error is
        // caught here so the figures stay sprites instead of the page going black.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield models shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield models pipeline"),
            bind_group_layouts: &[
                Some(&camera_layout),
                Some(&picture_layout),
                Some(&figure_layout),
            ],
            immediate_size: 0,
        });
        let pipeline = skinned_pipeline(
            device,
            &shader,
            &layout,
            "fs_model",
            &[written(SCENE_FORMAT), written(VELOCITY_FORMAT)],
            1,
        );
        let checked = scope.pop();
        // Refused anti-aliasing pipelines leave the figures drawn one sample a pixel.
        let aa_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let aa = aa_pipelines(
            device,
            &shader,
            [&camera_layout, &picture_layout, &figure_layout],
        );
        let aa_checked = aa_scope.pop();
        let inbox = Rc::new(RefCell::new(Inbox::default()));
        let checked_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let pipeline = match checked.await {
                None => Ok(()),
                Some(error) => Err(error.to_string()),
            };
            let aa_pipelines = match aa_checked.await {
                None => Ok(()),
                Some(error) => Err(error.to_string()),
            };
            let mut inbox = checked_inbox.borrow_mut();
            inbox.pipeline = Some(pipeline);
            inbox.aa_pipelines = Some(aa_pipelines);
        });
        let shared_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let shared = load_shared(previews).await;
            shared_inbox.borrow_mut().shared = Some(shared);
        });
        let weapon_inbox = Rc::clone(&inbox);
        spawn_local(async move {
            let manifest = load_weapon_manifest().await;
            weapon_inbox.borrow_mut().weapon_manifest = Some(manifest);
        });
        let mut identity_joints = Vec::with_capacity(128);
        for value in Mat4::IDENTITY.0.iter().chain(&Mat4::IDENTITY.0) {
            identity_joints.extend_from_slice(&value.to_le_bytes());
        }
        let weapon_joints = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("battlefield weapon identity joints"),
            contents: &identity_joints,
            usage: wgpu::BufferUsages::STORAGE,
        });
        Self {
            device: device.clone(),
            pipeline,
            pipeline_check: PipelineCheck::Pending,
            aa,
            aa_check: PipelineCheck::Pending,
            aa_mode: AaMode::default(),
            aa_logged: None,
            aa_toggle: None,
            msaa_active: true,
            msaa_hold_frames: 30,
            layer: None,
            layer_rect: None,
            showcase_fit: None,
            walk_forms: Vec::new(),
            breath_ms: 0.0,
            paused: false,
            camera,
            pbr,
            camera_group,
            picture_layout,
            figure_layout,
            weapon_joints,
            sampler,
            inbox,
            shared: None,
            weapon_manifest: None,
            prefer_high_poly_weapons: false,
            wanted: BTreeSet::new(),
            wanted_custom: BTreeMap::new(),
            wanted_weapons: BTreeSet::new(),
            characters: BTreeMap::new(),
            weapons: BTreeMap::new(),
            animators: BTreeMap::new(),
            motions: None,
            motion_requests: BTreeSet::new(),
            pending_cues: Vec::new(),
            holds: BTreeMap::new(),
            loadout_states: BTreeMap::new(),
            drawn: BTreeMap::new(),
            anchors: BTreeMap::new(),
            weapon_anchors: BTreeMap::new(),
            blade_swings: BTreeMap::new(),
            gear_impacts: Vec::new(),
            body_impacts: Vec::new(),
            contacts: Vec::new(),
            bowstrings: BTreeMap::new(),
            slings: Vec::new(),
            plates: BTreeMap::new(),
            releases: BTreeMap::new(),
            log: Vec::new(),
            ik_backend: IkBackend::default(),
            locals: Vec::new(),
            worlds: Vec::new(),
            joints: Vec::new(),
            joint_bytes: Vec::new(),
        }
    }

    /// Sets this frame's `camera` at `now_ms` (`previous`, the last frame's view-projection, for
    /// the velocity), before `draw`, and where this frame's figures are on its screen.
    pub fn set_camera(
        &mut self,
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
        let widened = if self.aa_mode().widens_highlights() {
            1.0
        } else {
            0.0
        };
        let size = [camera.width as f32, camera.height as f32, widened, 0.0];
        let view_projection = camera.view_projection();
        // Keep offscreen shadow casters and pose histories, but skip
        // rasterizing their full PBR streams in the camera pass.
        for state in self.drawn.values_mut() {
            state.visible = state.in_take
                && aa::screen_rect(
                    &view_projection,
                    [state.reach],
                    [camera.width, camera.height],
                )
                .is_some();
        }
        self.layer_rect = aa::screen_rect(
            &view_projection,
            self.drawn
                .values()
                .filter(|s| s.visible)
                .map(|state| state.reach),
            [camera.width, camera.height],
        );
        let mut camera_bytes = [0_u8; CAMERA_BYTES as usize];
        for (index, value) in view_projection
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .enumerate()
        {
            let at = index * 4;
            camera_bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        queue.write_buffer(&self.camera, 0, &camera_bytes);
    }

    /// The shared PBR environment (HDR IBL cubemap + SH irradiance + light uniform).
    pub fn pbr_environment(&self) -> &PbrEnvironment {
        &self.pbr
    }

    /// Replaces the PBR IBL cubemap and SH diffuse irradiance from a level skybox [`Cubemap`].
    pub fn set_pbr_cubemap(
        &mut self,
        queue: &wgpu::Queue,
        cubemap: &Cubemap,
        exposure: f32,
        rotation_deg: f32,
    ) {
        self.pbr.set_cubemap(queue, cubemap, exposure, rotation_deg);
    }

    /// Updates runtime PBR lighting parameters (sun angles, intensities, IBL, overrides).
    pub fn set_pbr_settings(&mut self, queue: &wgpu::Queue, settings: PbrLightSettings) {
        self.pbr.set_settings(queue, settings);
    }

    /// Draws the modelled figures into `targets`: anti-aliased through their layer, or one sample
    /// a pixel straight in.
    pub fn draw(&mut self, encoder: &mut wgpu::CommandEncoder, targets: &DrawTargets<'_>) {
        if self.drawn.is_empty() {
            if let Some(layer) = &self.layer
                && layer.scene_depth != *targets.depth
            {
                self.layer = None;
            }
            return;
        }
        // Keep hardware 4x MSAA active with hysteresis (ON <= 15, OFF > 18 visible actors) plus
        // a 30-frame (~1 s) hold so wide cuts never flicker AA while preserving 30 FPS headroom.
        let vis = self.visible_count();
        self.msaa_hold_frames = self.msaa_hold_frames.saturating_add(1);
        let want_msaa = if vis <= 15 {
            true
        } else if vis > 18 {
            false
        } else {
            self.msaa_active
        };
        if want_msaa != self.msaa_active && self.msaa_hold_frames >= 30 {
            self.msaa_active = want_msaa;
            self.msaa_hold_frames = 0;
        }
        if self.aa_mode() == AaMode::Off || !self.msaa_active {
            let mut pass = begin_scene_pass(encoder, "battlefield models", targets);
            pass.set_pipeline(&self.pipeline);
            self.draw_figures(&mut pass);
            return;
        }
        let extent = targets.depth.texture().size();
        let size = [extent.width, extent.height];
        if self.layer.as_ref().is_none_or(|layer| layer.size != size) {
            self.layer = Some(self.new_layer(size, targets.depth));
        } else if let Some(layer) = &mut self.layer
            && layer.scene_depth != *targets.depth
        {
            layer.scene_depth_group =
                scene_depth_bind_group(&self.device, &self.aa.scene_depth_layout, targets.depth);
            layer.scene_depth = targets.depth.clone();
        }
        let Some(layer) = &self.layer else {
            return;
        };
        {
            let [red, green, blue, alpha] = LAYER_CLEAR.map(f64::from);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield models layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &layer.colour,
                    depth_slice: None,
                    resolve_target: Some(&layer.resolved),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: red,
                            g: green,
                            b: blue,
                            a: alpha,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &layer.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.aa.layer);
            pass.set_bind_group(3, &layer.scene_depth_group, &[]);
            self.draw_figures(&mut pass);
        }
        let mut pass = begin_scene_pass(encoder, "battlefield models motion", targets);
        pass.set_pipeline(&self.aa.motion);
        self.draw_figures(&mut pass);
        // The rectangle is the camera's screen; the targets may be a frame behind a resize.
        let Some([x, y, width, height]) = self.layer_rect else {
            return;
        };
        let (width, height) = (
            width.min(size[0].saturating_sub(x)),
            height.min(size[1].saturating_sub(y)),
        );
        if width == 0 || height == 0 {
            return;
        }
        pass.set_pipeline(&self.aa.composite);
        pass.set_bind_group(0, &layer.composite_group, &[]);
        pass.set_scissor_rect(x, y, width, height);
        pass.draw(0..3, 0..1);
    }

    /// The shadow pipeline shares the main pass's figure and joint bindings.
    pub(crate) fn figure_layout(&self) -> &wgpu::BindGroupLayout {
        &self.figure_layout
    }

    /// The shadow pass uses only the position, joint and weight streams.
    pub(crate) fn draw_shadow(&self, pass: &mut wgpu::RenderPass<'_>) {
        let crowd = self.drawn.len() > 6;
        for state in self
            .drawn
            .values()
            .filter(|s| s.in_take && (!crowd || s.visible))
        {
            let Some(Slot::Ready(character)) = self.characters.get(&state.character) else {
                continue;
            };
            draw_shadow_mesh(
                pass,
                &state.group,
                &character.vertices,
                state.closed.as_ref(),
                &character.indices,
                character.index_count,
            );
            for weapon in state.weapons.iter().filter(|w| w.active_this_frame) {
                let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&weapon.mesh_id) else {
                    continue;
                };
                draw_shadow_mesh(
                    pass,
                    &weapon.group,
                    &mesh.vertices,
                    None,
                    &mesh.indices,
                    mesh.index_count,
                );
            }
        }
    }

    /// Draws every modelled figure and its attached rigid weapons with the pass's active pipeline.
    fn draw_figures(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, &self.camera_group, &[]);
        for state in self.drawn.values().filter(|s| s.visible) {
            let Some(Slot::Ready(character)) = self.characters.get(&state.character) else {
                continue;
            };
            draw_skinned_mesh(
                pass,
                &character.pictures,
                &state.group,
                &character.vertices,
                state.closed.as_ref(),
                &character.indices,
                character.index_count,
            );
            for weapon in state.weapons.iter().filter(|w| w.active_this_frame) {
                let Some(WeaponSlot::Ready(mesh)) = self.weapons.get(&weapon.mesh_id) else {
                    continue;
                };
                draw_skinned_mesh(
                    pass,
                    &mesh.pictures,
                    &weapon.group,
                    &mesh.vertices,
                    None,
                    &mesh.indices,
                    mesh.index_count,
                );
            }
        }
    }

    /// The figures' layer `size` pixels.
    fn new_layer(&self, size: [u32; 2], scene_depth: &wgpu::TextureView) -> Layer {
        let resolved = layer_view(&self.device, size, &LAYER_RESOLVED);
        let composite_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("battlefield models layer composite"),
            layout: &self.aa.composite_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolved),
            }],
        });
        let scene_depth_group =
            scene_depth_bind_group(&self.device, &self.aa.scene_depth_layout, scene_depth);
        Layer {
            size,
            scene_depth: scene_depth.clone(),
            colour: layer_view(&self.device, size, &LAYER_COLOUR),
            depth: layer_view(&self.device, size, &LAYER_DEPTH),
            resolved,
            composite_group,
            scene_depth_group,
        }
    }
}

fn scene_depth_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    scene_depth: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("battlefield models scene depth"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(scene_depth),
        }],
    })
}

/// A pass over the scene's colour, velocity and depth in `targets`, keeping what they hold.
fn begin_scene_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    label: &str,
    targets: &DrawTargets<'_>,
) -> wgpu::RenderPass<'encoder> {
    let kept = wgpu::Operations {
        load: wgpu::LoadOp::Load,
        store: wgpu::StoreOp::Store,
    };
    let attachment = |view| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: kept,
        })
    };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[attachment(targets.colour), attachment(targets.velocity)],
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
    })
}

/// The format of a layer target holding `kind`: the scene's own.
fn layer_format(kind: LayerKind) -> wgpu::TextureFormat {
    match kind {
        LayerKind::Colour => SCENE_FORMAT,
        LayerKind::Depth => countersplat_render::DEPTH_FORMAT,
    }
}

/// A view of a new texture for the layer's `target`, `size` pixels.
fn layer_view(device: &wgpu::Device, size: [u32; 2], target: &LayerTarget) -> wgpu::TextureView {
    let read = if target.sampled {
        wgpu::TextureUsages::TEXTURE_BINDING
    } else {
        wgpu::TextureUsages::empty()
    };
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(target.label),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: target.samples,
            dimension: wgpu::TextureDimension::D2,
            format: layer_format(target.kind),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | read,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// A colour target written whole, unblended.
fn written(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

/// A colour target left as it is.
fn masked(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::empty(),
    })
}

/// A skinned figures' pipeline: six vertex streams (position, normal, tangent, uv, joints,
/// weights), opaque through `fragment` into `targets` of `samples` samples, depth-tested and
/// written.
fn skinned_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    fragment: &str,
    targets: &[Option<wgpu::ColorTargetState>],
    samples: u32,
) -> wgpu::RenderPipeline {
    let attributes = [
        wgpu::vertex_attr_array![0 => Float32x3],
        wgpu::vertex_attr_array![1 => Float32x3],
        wgpu::vertex_attr_array![5 => Float32x4],
        wgpu::vertex_attr_array![2 => Float32x2],
        wgpu::vertex_attr_array![3 => Uint16x4],
        wgpu::vertex_attr_array![4 => Float32x4],
    ];
    let strides = [12, 12, 16, 8, 8, 16];
    let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = attributes
        .iter()
        .zip(strides)
        .map(|(attributes, array_stride)| {
            Some(wgpu::VertexBufferLayout {
                array_stride,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            })
        })
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_model"),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: countersplat_render::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

/// The anti-aliased figures' pipelines, from the figures' `shader` and its three bind group
/// layouts (camera, pictures, figure).
fn aa_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    figure_layouts: [&wgpu::BindGroupLayout; 3],
) -> AaPipelines {
    let picture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let scene_depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("battlefield models scene depth"),
        entries: &[picture(0, wgpu::TextureSampleType::Depth)],
    });
    let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("battlefield models layer composite"),
        entries: &[picture(
            0,
            wgpu::TextureSampleType::Float { filterable: false },
        )],
    });
    let [camera, pictures, figure] = figure_layouts;
    let layer_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("battlefield models layer"),
        bind_group_layouts: &[
            Some(camera),
            Some(pictures),
            Some(figure),
            Some(&scene_depth_layout),
        ],
        immediate_size: 0,
    });
    let motion_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("battlefield models motion"),
        bind_group_layouts: &[Some(camera), Some(pictures), Some(figure)],
        immediate_size: 0,
    });
    let layer = skinned_pipeline(
        device,
        shader,
        &layer_layout,
        "fs_model_layer",
        &[written(layer_format(LAYER_COLOUR.kind))],
        LAYER_COLOUR.samples,
    );
    let motion = skinned_pipeline(
        device,
        shader,
        &motion_layout,
        "fs_model_motion",
        &[masked(SCENE_FORMAT), written(VELOCITY_FORMAT)],
        1,
    );
    let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("battlefield models layer composite"),
        source: wgpu::ShaderSource::Wgsl(LAYER_SHADER.into()),
    });
    let composite_pipeline_layout =
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield models layer composite"),
            bind_group_layouts: &[Some(&composite_layout)],
            immediate_size: 0,
        });
    let premultiplied = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("battlefield models layer composite"),
        layout: Some(&composite_pipeline_layout),
        vertex: wgpu::VertexState {
            module: &composite_shader,
            entry_point: Some("vs_layer"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &composite_shader,
            entry_point: Some("fs_layer"),
            compilation_options: Default::default(),
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: premultiplied,
                        alpha: premultiplied,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                masked(VELOCITY_FORMAT),
            ],
        }),
        primitive: wgpu::PrimitiveState::default(),
        // In the motion pass, which keeps the scene's depth: the layer is already hidden by it.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: countersplat_render::DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    AaPipelines {
        layer,
        motion,
        composite,
        scene_depth_layout,
        composite_layout,
    }
}
