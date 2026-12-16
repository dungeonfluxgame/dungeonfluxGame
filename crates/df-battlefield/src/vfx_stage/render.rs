use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use countersplat_render::camera::Mat4;

use super::gpu::{DynamicVertexBuffer, Pipelines, SHADER, STAGE_BYTES, bind, sprite_array};
use super::{LogClock, VfxStage};
use crate::camera::CameraFrame;
use crate::footsteps::{FOOTSTEP_FAMILY, Footsteps};
use crate::vfx::MAX_FAMILIES;
use crate::vfx_play::VfxPlay;
use crate::vfx_shapes::{Mask, Paint, VfxVertex, billboard};
use crate::wire::{GridView, VfxLogReport};

/// The family (by id in the effect library) of the floating dust; a family the library lacks
/// falls back to its first.
const DUST_FAMILY: &str = "gold";
/// How many dust motes drift over the battle area, how high they float and how big they are.
const DUST_MOTES: u32 = 36;
const DUST_HEIGHT_M: f32 = 3.0;
const DUST_SIZE_M: f32 = 0.009;
/// How the dust drifts, in metres a second.
const DUST_DRIFT_MPS: f32 = 0.12;

/// The pictures the stage draws into: the scene, its velocity and its depth.
pub struct DrawTargets<'a> {
    pub colour: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
}

impl VfxStage {
    pub fn new(device: &wgpu::Device, level: &str) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("battlefield vfx stage"),
            size: STAGE_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield vfx bindings"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("battlefield sprites"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let empty = sprite_array(device, [1, 1], 1);
        let bind_group = bind(device, &layout, &uniform, &empty, &sampler);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("battlefield vfx shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield vfx pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = Pipelines {
            device,
            shader: &shader,
            layout: &pipeline_layout,
        };
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("battlefield vfx depth"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let effect_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("battlefield volume pipeline"),
            bind_group_layouts: &[Some(&layout), Some(&depth_layout)],
            immediate_size: 0,
        });
        let pieces = Pipelines {
            device,
            shader: &shader,
            layout: &effect_layout,
        }
        .pieces();
        Self {
            preview: None,
            cast: None,
            shot: None,
            exposure_share: 0.0,
            pieces,
            depth_layout,
            scene_depth: None,
            solids: pipelines.solids(),
            sprites: pipelines.sprites(),
            layout,
            bind_group,
            uniform,
            sampler,
            library: None,
            families: BTreeMap::new(),
            family_table: vec![0; MAX_FAMILIES * 32],
            tints: [[0.0; 3]; MAX_FAMILIES],
            layers: BTreeMap::new(),
            sprite_texture: None,
            layer_px: [256, 384],
            static_layer_count: 0,
            dynamic_layers_used: 0,
            dynamic_standees: BTreeMap::new(),
            pending_standees: Rc::new(RefCell::new(Vec::new())),
            play: VfxPlay::default(),
            footsteps: Footsteps::default(),
            figures: Vec::new(),
            breath_ms: 0.0,
            stood: BTreeMap::new(),
            last_frame_ms: None,
            eye: [0.0; 3],
            area: None,
            level: level.to_owned(),
            log: VfxLogReport::default(),
            log_sent_ms: 0.0,
            play_clock: (0.0, 0.0),
            stage_clock: (0.0, 0.0),
            sprite_now: Vec::new(),
            sprite_before: Vec::new(),
            sprite_prev: Vec::new(),
            upload_bytes: Vec::new(),
            sprite_buf: DynamicVertexBuffer::new("battlefield sprites"),
            sprite_before_buf: DynamicVertexBuffer::new("battlefield sprites before"),
            missile_buf: DynamicVertexBuffer::new("battlefield missiles"),
            missile_before_buf: DynamicVertexBuffer::new("battlefield missiles before"),
            piece_buf: DynamicVertexBuffer::new("battlefield effects"),
            bowstrings: Vec::new(),
            slings: Vec::new(),
        }
    }

    /// The battle `grid`'s area, for the dust.
    pub fn set_battle(&mut self, grid: &GridView) {
        let floor = grid.origin_m[1];
        self.area = Some((
            [grid.origin_m[0], floor, grid.origin_m[2]],
            [
                grid.origin_m[0] + f32::from(grid.cols) * grid.square_m,
                floor + DUST_HEIGHT_M,
                grid.origin_m[2] + f32::from(grid.rows) * grid.square_m,
            ],
        ));
    }

    /// Draws the sprites, missiles and effects at `now_ms`, seen through the camera `set_camera`
    /// gave this frame, into `targets`.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DrawTargets<'_>,
        now_ms: f64,
    ) -> crate::atmosphere::spill::Lights {
        let before_ms = self.last_frame_ms.unwrap_or(now_ms);
        self.last_frame_ms = Some(now_ms);
        let mut frame = self
            .play
            .build_exposed(now_ms, before_ms, self.exposure_share);
        if let Some(shot) = self.shot {
            shot.emit_exposed(
                &mut frame,
                self.family(if shot.model.is_some() {
                    "steel"
                } else {
                    "arcane"
                }),
                self.exposure_share,
            );
        }
        let played = self.play.take_log();
        if !played.is_empty() {
            let played = self.on_page_clock(played, LogClock::Stage);
            self.log.entries.extend(played);
        }
        self.fill_sprite_vertices(self.eye);
        let mut quads = frame.quads;
        if let Some(aura) = self.preview {
            aura.emit(&mut quads, ((now_ms / 1000.0) % 3600.0) as f32);
        }
        if let Some(cast) = self.cast {
            let shutter = (now_ms - before_ms) as f32 * self.exposure_share * 0.001;
            cast.emit_exposed(&mut quads, ((now_ms / 1000.0) % 3600.0) as f32, shutter);
        }
        self.dress_figures(&mut quads, now_ms);
        let lights = crate::atmosphere::spill::Lights::collect(&quads, &self.tints);
        // A taut cord needs a continuous edge, including where the nock
        // meets the draw hand. The glow of a beam fades at both ends.
        let start = frame.missiles.len();
        for string in &self.bowstrings {
            crate::projectiles::add_string(
                &mut frame.missiles,
                string.top,
                string.nock,
                string.bottom,
            );
        }
        frame
            .missiles_before
            .extend(frame.missiles[start..].iter().map(|v| [v[0], v[1], v[2]]));
        frame.missiles.extend_from_slice(&self.slings);
        frame
            .missiles_before
            .extend(self.slings.iter().map(|v| [v[0], v[1], v[2]]));
        // The same lit mesh shown in flight sits on the string up to the release frame.
        for string in self.bowstrings.iter().filter(|s| s.is_drawing) {
            let model = crate::vfx::Model::Arrow;
            let origin = string.arrow_origin();
            let start = frame.missiles.len();
            crate::projectiles::add_missile(
                &mut frame.missiles,
                model,
                origin,
                string.arrow_direction,
                0.,
            );
            frame
                .missiles_before
                .extend(frame.missiles[start..].iter().map(|v| [v[0], v[1], v[2]]));
        }
        self.dust(&mut quads, now_ms);
        self.footsteps
            .draw(&mut quads, self.family(FOOTSTEP_FAMILY), now_ms);
        if self.sprite_now.is_empty() && frame.missiles.is_empty() && quads.is_empty() {
            return lights;
        }
        self.sprite_buf
            .upload(device, queue, &self.sprite_now, &mut self.upload_bytes);
        self.sprite_before_buf
            .upload(device, queue, &self.sprite_before, &mut self.upload_bytes);
        self.missile_buf
            .upload(device, queue, &frame.missiles, &mut self.upload_bytes);
        self.missile_before_buf.upload(
            device,
            queue,
            &frame.missiles_before,
            &mut self.upload_bytes,
        );
        self.piece_buf
            .upload(device, queue, &quads, &mut self.upload_bytes);
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        if !self.sprite_now.is_empty() || !frame.missiles.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield vfx"),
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
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            for (pipeline, now_buf, before_buf) in [
                (&self.sprites, &self.sprite_buf, &self.sprite_before_buf),
                (&self.solids, &self.missile_buf, &self.missile_before_buf),
            ] {
                if let (Some((now_slice, count)), Some((before_slice, _))) =
                    (now_buf.slice(), before_buf.slice())
                {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, now_slice);
                    pass.set_vertex_buffer(1, before_slice);
                    pass.draw(0..count, 0..1);
                }
            }
        }
        if let Some((slice, count)) = self.piece_buf.slice() {
            // Resolve after every depth writer. A fragment can see the near
            // side of a volume even if its centre is behind a character.
            if self
                .scene_depth
                .as_ref()
                .is_none_or(|(view, _)| view != targets.depth)
            {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("battlefield vfx depth"),
                    layout: &self.depth_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(targets.depth),
                    }],
                });
                self.scene_depth = Some((targets.depth.clone(), group));
            }
            let Some((_, depth)) = &self.scene_depth else {
                return lights;
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("battlefield volumes"),
                color_attachments: &[attachment(targets.colour)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pieces);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, depth, &[]);
            pass.set_vertex_buffer(0, slice);
            pass.draw(0..count, 0..1);
        }
        lights
    }

    /// Dust motes drifting slowly over the battle area, each on its own loop, at `now_ms`.
    fn dust(&self, quads: &mut Vec<VfxVertex>, now_ms: f64) {
        let Some((low, high)) = self.area else {
            return;
        };
        let family = self.family(DUST_FAMILY);
        let seconds = (now_ms / 1000.0 % 3600.0) as f32;
        for mote in 0..DUST_MOTES {
            let seed = |salt: u32| {
                let hashed = (mote.wrapping_mul(2_654_435_761) ^ salt.wrapping_mul(40_503))
                    .wrapping_mul(2_246_822_519);
                (hashed >> 8) as f32 / (1 << 24) as f32
            };
            let span = |axis: usize, share: f32| low[axis] + (high[axis] - low[axis]) * share;
            let drift = seconds * DUST_DRIFT_MPS;
            let wrap = |start: f32, axis: usize| {
                let size = (high[axis] - low[axis]).max(0.1);
                let travelled = (start - low[axis] + drift * (0.4 + seed(7 + axis as u32))) % size;
                low[axis] + travelled
            };
            let at = [
                wrap(span(0, seed(1)), 0),
                span(1, 0.1 + 0.9 * seed(2)) + (seconds * 0.4 + seed(3) * 6.0).sin() * 0.15,
                wrap(span(2, seed(4)), 2),
            ];
            let paint = Paint {
                family,
                mask: Mask::Dust,
                life: 0.5,
                seed: seed(5),
                strength: 0.18 + 0.22 * seed(6),
            };
            billboard(quads, at, DUST_SIZE_M * (0.6 + seed(8)), &paint);
        }
    }

    /// Sets this frame's `camera` at `now_ms` (`previous`, the last frame's view-projection, for
    /// the velocity), before `draw`.
    pub fn set_camera(
        &mut self,
        queue: &wgpu::Queue,
        camera: &CameraFrame,
        previous: &Mat4,
        now_ms: f64,
    ) {
        self.eye = camera.eye;
        self.play.eye = camera.eye;
        // The shaders' clock wraps hourly, so its seconds keep their precision.
        let eye = [
            camera.eye[0],
            camera.eye[1],
            camera.eye[2],
            ((now_ms / 1000.0) % 3600.0) as f32,
        ];
        let size = [
            camera.width as f32,
            camera.height as f32,
            camera.near,
            camera.far,
        ];
        let view_projection = camera.view_projection();
        let mut bytes = [0_u8; STAGE_BYTES as usize];
        for (index, value) in view_projection
            .iter()
            .chain(previous)
            .chain(&eye)
            .chain(&size)
            .enumerate()
        {
            let at = index * 4;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[160..160 + self.family_table.len()].copy_from_slice(&self.family_table);
        queue.write_buffer(&self.uniform, 0, &bytes);
    }
}
