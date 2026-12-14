//! A short exposure of the moving prop. In battle the old edge stays where
//! it passed in world space. Only the preview cancels turntable motion.
use crate::weapons::{WeaponAnchors, WeaponTrail, WeaponTrailSample};
use df_rig::{Quat, Vec3};

const EXPOSURE_MS: f64 = 96.0;
const MAX_GAP_MS: f64 = 80.0;
const STEPS: usize = 6;
const STRIDE: usize = 7 * 4;

pub(super) fn supports(clip: &str) -> bool {
    matches!(clip, "attack" | "charged_slash" | "dual_blade_spin")
}

#[derive(Default)]
pub(crate) struct Swing {
    history: WeaponTrail,
    phase_s: Option<f32>,
    battle_reach: Option<f32>,
    bytes: Vec<u8>,
    #[cfg(target_arch = "wasm32")]
    renderer: Option<Renderer>,
}

fn tip(sample: &WeaponTrailSample) -> Vec3 {
    Vec3::from_array(sample.tip)
}

fn intensity(a: &WeaponTrailSample, b: &WeaponTrailSample) -> f32 {
    let speed = (tip(b) - tip(a)).length() * (1000.0 / (b.at_ms - a.at_ms)) as f32;
    let length = (tip(b) - Vec3::from_array(b.blade_base)).length();
    let gain = 1.0 / length.clamp(0.50, 1.0).sqrt();
    let t = ((speed * gain - 2.35) / 7.65).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Time-weighted cubic interpolation through the rendered samples. Preserve
// the rigid span, even with only two samples on a 30 Hz sweep.
fn edge(samples: &[WeaponTrailSample], i: usize, u: f32) -> (Vec3, Vec3) {
    let a = samples[i];
    let b = samples[i + 1];
    let before = samples[i.saturating_sub(1)];
    let after = samples[(i + 2).min(samples.len() - 1)];
    let dt = b.at_ms - a.at_ms;
    let left = (dt / (b.at_ms - before.at_ms)) as f32;
    let right = (dt / (after.at_ms - a.at_ms)) as f32;
    let curve = |p: [f32; 3], q: [f32; 3], r: [f32; 3], s: [f32; 3]| {
        let [p, q, r, s] = [p, q, r, s].map(Vec3::from_array);
        q.lerp(r, u * u * (3.0 - 2.0 * u)) + (r - p) * (left * u * (1.0 - u) * (1.0 - u))
            - (s - q) * (right * u * u * (1.0 - u))
    };
    let base = curve(
        before.blade_base,
        a.blade_base,
        b.blade_base,
        after.blade_base,
    );
    let end = curve(before.tip, a.tip, b.tip, after.tip);
    let axis = tip(&a) - Vec3::from_array(a.blade_base);
    let length =
        axis.length() * (1.0 - u) + (tip(&b) - Vec3::from_array(b.blade_base)).length() * u;
    (
        base,
        (end - base).normalized().map_or(axis, |dir| dir * length),
    )
}

impl Swing {
    pub fn clear(&mut self) {
        self.phase_s = None;
        self.history.clear();
        self.bytes.clear();
    }

    /// A lunge or a turn is part of a battle performance. Transforming
    /// previous points with the new root drags the trail off that path.
    pub fn sample_battle(&mut self, phase_s: f32, anchors: WeaponAnchors, at_ms: f64) {
        let tip = Vec3::from_array(anchors.tip_world_pos);
        let lever = (tip - Vec3::from_array(anchors.grip_world_pos)).length();
        let reach = (lever * 0.82).clamp(0.23, 0.98);
        if self
            .history
            .samples()
            .last()
            .is_some_and(|last| (tip - Vec3::from_array(last.tip)).length() > reach * 2.0)
        {
            self.clear();
        }
        self.sample(phase_s, anchors, at_ms, [0.; 3], 0.);
        self.battle_reach = Some(reach);
    }

    pub fn sample(
        &mut self,
        phase_s: f32,
        anchors: WeaponAnchors,
        at_ms: f64,
        point: [f32; 3],
        heading: f32,
    ) {
        self.battle_reach = None;
        let turn = Quat::from_axis_angle(Vec3::UP, -heading);
        let local = |v| turn.rotate(Vec3::from_array(v) - Vec3::from_array(point));
        let base = local(anchors.blade_base_world_pos);
        let tip = local(anchors.tip_world_pos);
        if self.phase_s.is_some_and(|old| phase_s <= old)
            || self
                .history
                .samples()
                .last()
                .is_some_and(|last| at_ms <= last.at_ms || at_ms - last.at_ms > MAX_GAP_MS)
        {
            self.clear();
        }
        self.phase_s = Some(phase_s);
        self.history.prune(at_ms, EXPOSURE_MS + MAX_GAP_MS);
        self.history.push(base.to_array(), tip.to_array(), at_ms);
    }

    fn strip(&mut self, vp: &[f32; 16], point: [f32; 3], heading: f32, strength: f32) {
        self.bytes.clear();
        let samples = self.history.samples();
        if samples.len() < 2 || strength <= 0.0 {
            return;
        }
        let last = samples.len() - 1;
        let now = samples[last].at_ms;
        let exposure = if self.battle_reach.is_some() {
            56.
        } else {
            EXPOSURE_MS
        };
        let span_ms = (now - samples[0].at_ms).min(exposure);
        let turn = Quat::from_axis_angle(Vec3::UP, heading);
        let mut distance = 0.0;
        let mut next = intensity(&samples[last - 1], &samples[last]);
        // Traverse back from the fresh edge. Ease the intensity across shared
        // vertices and bound exposure in metres as well as milliseconds.
        for i in (0..last).rev() {
            let a = samples[i];
            let b = samples[i + 1];
            let current = intensity(&a, &b);
            let prior = if i > 0 {
                intensity(&samples[i - 1], &a)
            } else {
                current
            };
            let length = (tip(&b) - tip(&a)).length();
            let reach = self.battle_reach.unwrap_or_else(|| {
                0.65 + 0.85 * (tip(&b) - Vec3::from_array(b.blade_base)).length()
            });
            if current + next + prior > 0.0 || !self.bytes.is_empty() {
                for k in usize::from(!self.bytes.is_empty())..=STEPS {
                    let t = k as f32 / STEPS as f32;
                    let age_ms = now - b.at_ms + f64::from(t) * (b.at_ms - a.at_ms);
                    let age = ((age_ms / span_ms) as f32).max((distance + length * t) / reach);
                    let gain = strength * (0.5 * current + 0.5 * (next + (prior - next) * t));
                    let (base, axis) = edge(samples, i, 1.0 - t);
                    for span in [0.20_f32, 1.045] {
                        let along = if self.battle_reach.is_some() {
                            span.min(1.)
                        } else {
                            span
                        };
                        let v = Vec3::from_array(point) + turn.rotate(base + axis * along);
                        let clip =
                            |r: usize| vp[r] * v.x + vp[r + 4] * v.y + vp[r + 8] * v.z + vp[r + 12];
                        for value in [clip(0), clip(1), clip(2), clip(3), span, age, gain] {
                            self.bytes.extend_from_slice(&value.to_le_bytes());
                        }
                    }
                    if age >= 1.0 {
                        return;
                    }
                }
            }
            next = current;
            distance += length;
            if now - a.at_ms >= span_ms || distance >= reach {
                break;
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
struct Renderer {
    pipeline: wgpu::RenderPipeline,
    vertices: wgpu::Buffer,
}

#[cfg(target_arch = "wasm32")]
impl Renderer {
    fn new(device: &wgpu::Device) -> Self {
        use wgpu::*;
        let shader = device.create_shader_module(include_wgsl!("swing.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("creator tip exposure"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs_arc"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: STRIDE as u64,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &vertex_attr_array![0 => Float32x4, 1 => Float32x3],
                })],
            },
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs_arc"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: super::SCENE_FORMAT,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::RED | ColorWrites::GREEN | ColorWrites::BLUE,
                })],
            }),
            depth_stencil: Some(DepthStencilState {
                format: countersplat_render::DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let vertices = device.create_buffer(&BufferDescriptor {
            label: Some("creator swept strip"),
            size: (crate::weapons::MAX_TRAIL_SAMPLES * (STEPS + 1) * 2 * STRIDE) as u64,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, vertices }
    }
}

#[cfg(target_arch = "wasm32")]
impl Swing {
    #[allow(clippy::too_many_arguments, reason = "borrows camera and targets")]
    pub fn draw(
        &mut self,
        gpu: &super::Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        vp: &[f32; 16],
        point: [f32; 3],
        heading: f32,
        strength: f32,
    ) {
        self.strip(vp, point, heading, strength);
        if self.bytes.len() < 4 * STRIDE {
            return;
        }
        let renderer = self
            .renderer
            .get_or_insert_with(|| Renderer::new(&gpu.device));
        gpu.queue.write_buffer(&renderer.vertices, 0, &self.bytes);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("creator swept tip"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &gpu.depth,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&renderer.pipeline);
        pass.set_vertex_buffer(0, renderer.vertices.slice(..));
        pass.draw(0..(self.bytes.len() / STRIDE) as u32, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEW: [f32; 16] = df_rig::Mat4::IDENTITY.0;

    fn anchors(angle: f32) -> WeaponAnchors {
        WeaponAnchors {
            blade_base_world_pos: [0.; 3],
            grip_world_pos: [0.; 3],
            tip_world_pos: [angle.sin(), 0.0, angle.cos()],
        }
    }

    #[test]
    fn only_the_three_swing_animations_can_draw() {
        for clip in ["attack", "charged_slash", "dual_blade_spin"] {
            assert!(supports(clip));
        }
        for clip in [
            "run",
            "walk",
            "combat_idle",
            "roundhouse_kick",
            "cast",
            "roll_dodge",
            "",
        ] {
            assert!(!supports(clip));
        }
    }

    #[test]
    fn turntable_and_slow_motion_are_dark_and_fast_arcs_keep_the_tip_radius() {
        let mut path = Swing::default();
        for i in 0..5 {
            let angle = i as f32 * 0.4;
            path.sample(angle, anchors(angle), i as f64 * 33.33, [0.; 3], angle);
        }
        path.strip(&VIEW, [0.; 3], 0., 1.);
        assert!(path.bytes.is_empty());
        path.clear();
        path.sample(0.0, anchors(0.0), 0., [0.; 3], 0.);
        path.sample(0.033, anchors(0.01), 33., [0.; 3], 0.);
        path.strip(&VIEW, [0.; 3], 0., 1.);
        assert!(path.bytes.is_empty());
        path.sample(0.066, anchors(1.25), 66., [0.; 3], 0.);
        path.strip(&VIEW, [0.; 3], 0., 1.);
        assert!(path.bytes.len() >= (STEPS + 1) * 2 * STRIDE);
        let (pairs, remainder) = path.bytes.as_chunks::<{ 2 * STRIDE }>();
        assert!(remainder.is_empty(), "incomplete strip vertex pair");
        for pair in pairs {
            let at = |i: usize| {
                f32::from_le_bytes(pair[STRIDE + i * 4..STRIDE + i * 4 + 4].try_into().unwrap())
            };
            assert!((at(0).hypot(at(2)) - 1.045).abs() < 0.001);
        }
        path.strip(&VIEW, [0.; 3], 0., 0.);
        assert!(path.bytes.is_empty());
    }

    #[test]
    fn battle_smear_starts_on_the_edge_and_retains_the_previous_world_position() {
        let mut swing = Swing::default();
        let first = anchors(0.);
        let mut next = anchors(0.23);
        next.tip_world_pos[0] += 0.21;
        next.blade_base_world_pos[0] += 0.21;
        swing.sample_battle(0., first, 0.);
        swing.sample_battle(0.033, next, 33.);
        swing.strip(&VIEW, [0.; 3], 0., 1.);
        let outer = |i: usize| -> [f32; 3] {
            std::array::from_fn(|j| {
                let start = (i * 2 + 1) * STRIDE + j * 4;
                f32::from_le_bytes(swing.bytes[start..start + 4].try_into().unwrap())
            })
        };
        for (i, p) in [(0, next), (STEPS, first)] {
            assert!(
                (Vec3::from_array(outer(i)) - Vec3::from_array(p.tip_world_pos)).length() < 1e-5
            );
        }
        next.tip_world_pos[0] += 5.;
        swing.sample_battle(0.066, next, 66.);
        swing.strip(&VIEW, [0.; 3], 0., 1.);
        assert!(swing.bytes.is_empty());
    }

    #[test]
    fn loop_pause_or_long_gap_cannot_bridge_samples() {
        let mut path = Swing::default();
        for (phase, now) in [(1., 0.), (0., 33.), (0., 66.), (0.1, 180.)] {
            path.sample(phase, anchors(phase), now, [0.; 3], 0.);
            assert_eq!(path.history.samples().len(), 1);
        }
        path.clear();
        assert!(path.history.samples().is_empty());
    }
}
