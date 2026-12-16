//! The looping idle guard: breathing, weight shift, subtle arm sway, and head scanning.
use std::f32::consts::TAU;

use super::stance::{Jitter, L, R};
use crate::synth::params::{
    Arm, HEAD_PITCH, HEAD_YAW, HIPS_ROLL, HIPS_SIDE, Leg, Params, SIDES, SPINE_PITCH,
};

/// The idle loop: the guard breathing, shifting its weight and scanning.
pub(super) struct Idle {
    base: Params,
    breath_deg: f32,
    scan_deg: f32,
    sway_deg: f32,
    phases: [f32; 4],
}

impl Idle {
    pub(super) fn new(base: Params, fatigue: f32, jitter: &mut Jitter) -> Self {
        Self {
            base,
            breath_deg: 1.2 * jitter.around_one(0.1) * (1.0 + fatigue),
            scan_deg: 6.0 * jitter.around_one(0.15),
            sway_deg: 2.0 * jitter.around_one(0.1),
            phases: [
                jitter.phase(),
                jitter.phase(),
                jitter.phase(),
                jitter.phase(),
            ],
        }
    }

    pub(super) fn at(&self, share: f32) -> Params {
        let angle = TAU * share;
        let [shift, scan, scan_fast, arms] = self.phases;
        let breath = angle.sin();
        let mut params = self.base;
        params.add(SPINE_PITCH, -self.breath_deg * breath);
        for side in SIDES {
            params.add_arm(side, Arm::ClavicleRaise, breath);
            params.add_arm(side, Arm::Down, self.sway_deg * (angle + arms).sin());
            params.add_arm(
                side,
                Arm::Forward,
                0.75 * self.sway_deg * (angle + arms).cos(),
            );
        }
        let weight_shift = (angle + shift).sin();
        params.add(HIPS_SIDE, 0.012 * weight_shift);
        params.add(HIPS_ROLL, 1.2 * weight_shift);
        params.add_leg(L, Leg::Knee, 2.0 * weight_shift);
        params.add_leg(R, Leg::Knee, -2.0 * weight_shift);
        params.add(
            HEAD_YAW,
            self.scan_deg * (angle + scan).sin() + 2.0 * (2.0 * angle + scan_fast).sin(),
        );
        params.add(HEAD_PITCH, 1.5 * (2.0 * angle + scan_fast).cos());
        params
    }
}
