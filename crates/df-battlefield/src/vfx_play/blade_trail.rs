//! Live blade-tip swing smear ring buffer and Catmull-Rom ribbon subdivision.

use crate::projectiles::distance;
use crate::vfx_shapes::{Mask, Paint, VfxVertex, blade_ribbon};
use crate::weapons::{BladeSwingSample, WeaponSlotKind, WeaponTrail, WeaponTrailSample};

use super::types::unit;

/// Active history window kept in a live blade-tip swing smear ribbon, in milliseconds.
const BLADE_TRAIL_SPAN_MS: f64 = 140.0;
/// Maximum gap between consecutive blade samples before starting a fresh ribbon, in milliseconds.
const BLADE_TRAIL_GAP_MS: f64 = 120.0;
/// How long a blade smear dissolves via `swing_mask` after the blade slows down or stops swinging.
const BLADE_TRAIL_DISSOLVE_MS: f64 = 140.0;
/// Blade-length-normalized tip speed threshold (metres/second) required to ignite a swing smear.
const BLADE_SWING_SPEED_MPS: f32 = 1.8;
/// Maximum tip jump between consecutive frames (metres) before treating it as a reset/teleport.
const BLADE_TRAIL_MAX_JUMP_M: f32 = 2.0;
/// Minimum physical blade span (metres) required to emit a ribbon sample.
const BLADE_TRAIL_MIN_SPAN_M: f32 = 0.05;
/// Subdivision steps per sample segment so fast swings form a smooth curved crescent even at 30 Hz.
const BLADE_TRAIL_SUBSTEPS: usize = 3;

/// Per-blade live trail ring buffer for an equipped blade in flight.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BladeTrail {
    trail: WeaponTrail,
    family: u32,
    seed: f32,
    last_fast_ms: Option<f64>,
    peak_speed_mps: f32,
}

impl BladeTrail {
    pub(crate) fn new(actor: &str, slot: WeaponSlotKind, family: u32) -> Self {
        let hash = actor.bytes().fold(slot as u64 + 1, |acc, byte| {
            acc.wrapping_mul(131).wrapping_add(u64::from(byte))
        });
        Self {
            trail: WeaponTrail::default(),
            family,
            seed: ((hash % 997) as f32) / 997.0,
            last_fast_ms: None,
            peak_speed_mps: 0.0,
        }
    }

    pub(crate) fn record(&mut self, sample: BladeSwingSample, family: u32) {
        let span_m = distance(sample.blade_base_world_pos, sample.tip_world_pos);
        if span_m < BLADE_TRAIL_MIN_SPAN_M {
            return;
        }
        self.family = family;
        let mut speed_mps = 0.0_f32;
        if let Some(last) = self.trail.samples().last().copied() {
            let dt_ms = sample.at_ms - last.at_ms;
            if dt_ms <= 0.0 {
                return;
            }
            let jump_m = distance(sample.tip_world_pos, last.tip);
            if dt_ms > BLADE_TRAIL_GAP_MS || jump_m > BLADE_TRAIL_MAX_JUMP_M {
                self.trail.clear();
                self.last_fast_ms = None;
                self.peak_speed_mps = 0.0;
            } else {
                let raw_speed = jump_m / (dt_ms as f32 * 0.001);
                let length_gain = 1.0 / span_m.clamp(0.35, 1.0).sqrt();
                speed_mps = raw_speed * length_gain;
            }
        }
        self.trail.prune(sample.at_ms, BLADE_TRAIL_SPAN_MS);
        self.trail.push(
            sample.blade_base_world_pos,
            sample.tip_world_pos,
            sample.at_ms,
        );
        if speed_mps >= BLADE_SWING_SPEED_MPS {
            self.last_fast_ms = Some(sample.at_ms);
            self.peak_speed_mps = self.peak_speed_mps.max(speed_mps);
        }
    }

    pub(crate) fn emit(&mut self, now_ms: f64, quads: &mut Vec<VfxVertex>) -> bool {
        self.trail
            .prune(now_ms, BLADE_TRAIL_SPAN_MS + BLADE_TRAIL_DISSOLVE_MS);
        let Some(last_sample) = self.trail.samples().last().copied() else {
            return false;
        };
        if now_ms - last_sample.at_ms > BLADE_TRAIL_SPAN_MS + BLADE_TRAIL_DISSOLVE_MS {
            return false;
        }
        let Some(fast_ms) = self.last_fast_ms else {
            // Keep warm samples briefly in case the swing is still accelerating out of wind-up.
            return now_ms - last_sample.at_ms <= BLADE_TRAIL_GAP_MS;
        };
        let since_fast_ms = (now_ms - fast_ms).max(0.0);
        if since_fast_ms >= BLADE_TRAIL_DISSOLVE_MS {
            return false;
        }
        let samples = self.trail.samples();
        if samples.len() < 2 {
            return true;
        }
        let life = (since_fast_ms / BLADE_TRAIL_DISSOLVE_MS).clamp(0.0, 1.0) as f32;
        let speed_strength = ((self.peak_speed_mps - BLADE_SWING_SPEED_MPS) / 4.5).clamp(0.45, 1.0);
        let strength = speed_strength * (1.0 - life * life);
        let edges = subdivide_blade_edges(samples);
        let paint = Paint {
            family: self.family,
            mask: Mask::Swing,
            life,
            seed: self.seed,
            strength,
        };
        blade_ribbon(quads, &edges, &paint);
        true
    }
}

/// Catmull-Rom interpolation across consecutive blade samples, preserving linear blade span so
/// wide swings stay curved without shrinking toward the pivot.
fn subdivide_blade_edges(samples: &[WeaponTrailSample]) -> Vec<([f32; 3], [f32; 3])> {
    let last = samples.len() - 1;
    let mut edges = Vec::with_capacity(last * BLADE_TRAIL_SUBSTEPS + 1);
    let catmull = |p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], t: f32| -> [f32; 3] {
        let t2 = t * t;
        let t3 = t2 * t;
        std::array::from_fn(|axis| {
            0.5 * ((2.0 * p1[axis])
                + (-p0[axis] + p2[axis]) * t
                + (2.0 * p0[axis] - 5.0 * p1[axis] + 4.0 * p2[axis] - p3[axis]) * t2
                + (-p0[axis] + 3.0 * p1[axis] - 3.0 * p2[axis] + p3[axis]) * t3)
        })
    };
    for i in 0..last {
        let s0 = samples[i.saturating_sub(1)];
        let s1 = samples[i];
        let s2 = samples[i + 1];
        let s3 = samples[(i + 2).min(last)];
        let len1 = distance(s1.blade_base, s1.tip);
        let len2 = distance(s2.blade_base, s2.tip);
        let start_step = usize::from(i > 0);
        for step in start_step..=BLADE_TRAIL_SUBSTEPS {
            let t = step as f32 / BLADE_TRAIL_SUBSTEPS as f32;
            let base = catmull(
                s0.blade_base,
                s1.blade_base,
                s2.blade_base,
                s3.blade_base,
                t,
            );
            let raw_tip = catmull(s0.tip, s1.tip, s2.tip, s3.tip, t);
            let target_len = len1 + (len2 - len1) * t;
            let dir = unit(std::array::from_fn(|axis| raw_tip[axis] - base[axis]));
            let tip = match dir {
                Some(d) => std::array::from_fn(|axis| base[axis] + d[axis] * target_len),
                None => raw_tip,
            };
            edges.push((base, tip));
        }
    }
    edges
}
