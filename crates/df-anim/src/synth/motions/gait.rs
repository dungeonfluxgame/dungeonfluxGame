//! Procedural locomotion cycles: walk, jog, sprint, sneak, heavy stride, wounded limp, and
//! crouch walk.
use std::f32::consts::{PI, TAU};

use super::stance::{Jitter, L, R, arm, couple_off_hand, posture_delta, two_handed};
use crate::foot_placement::{FootPhase, FootPhases};
use crate::synth::params::{
    Arm, FOOT_FLATTEN, HEAD_PITCH, HEAD_YAW, HIPS_DROP, HIPS_ROLL, HIPS_SIDE, HIPS_YAW, Leg,
    Params, SIDES, SPINE_PITCH, SPINE_ROLL, SPINE_YAW, Side,
};
use crate::synth::{LocomotionStyle, Posture, SynthRequest};

/// A gait's numbers: cycle time, the thighs' swing and bias, the knees' base, swing and stance
/// folds, the feet's lift and push, arm swing, the elbows' carry and the pelvis's motion
/// (degrees; hip offsets in hip heights).
pub(super) struct Gait {
    pub(super) cycle_s: f32,
    thigh_amp: [f32; 2],
    thigh_bias: f32,
    knee_base: f32,
    knee_swing: [f32; 2],
    knee_stance: f32,
    toe_up: f32,
    push_off: f32,
    arm_amp: f32,
    elbow: f32,
    bob: f32,
    sway: f32,
    pelvis_yaw: f32,
    pelvis_roll: f32,
    upper: Params,
}

/// A gait's table row: cycle s, thigh amplitude, thigh bias, knee base, knee swing, knee
/// stance, arm amplitude, elbow carry, lean, bob, sway.
type GaitRow = (f32, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32);

fn gait_row(style: LocomotionStyle) -> GaitRow {
    match style {
        LocomotionStyle::Walk => (1.1, 22.0, 0.0, 4.0, 55.0, 10.0, 14.0, 15.0, 3.0, 0.01, 0.02),
        LocomotionStyle::Jog => (
            0.76, 30.0, 4.0, 8.0, 78.0, 16.0, 24.0, 62.0, 9.0, 0.02, 0.015,
        ),
        LocomotionStyle::Sprint => (
            0.72, 40.0, 8.0, 12.0, 80.0, 20.0, 36.0, 82.0, 16.0, 0.02, 0.01,
        ),
        LocomotionStyle::Sneak => (
            1.4, 18.0, 30.0, 50.0, 40.0, 12.0, 8.0, 45.0, 22.0, 0.005, 0.02,
        ),
        LocomotionStyle::HeavyStride => (
            1.3, 24.0, 0.0, 6.0, 50.0, 12.0, 10.0, 22.0, 4.0, 0.02, 0.035,
        ),
        LocomotionStyle::WoundedLimp => {
            (1.4, 22.0, 2.0, 6.0, 55.0, 8.0, 8.0, 25.0, 10.0, 0.01, 0.03)
        }
        LocomotionStyle::CrouchWalk => (
            1.2, 20.0, 45.0, 80.0, 45.0, 10.0, 6.0, 40.0, 14.0, 0.005, 0.015,
        ),
    }
}

pub(super) fn gait_id(style: LocomotionStyle) -> &'static str {
    match style {
        LocomotionStyle::Walk => "synth.walk",
        LocomotionStyle::Jog => "synth.jog",
        LocomotionStyle::Sprint => "synth.sprint",
        LocomotionStyle::Sneak => "synth.sneak",
        LocomotionStyle::HeavyStride => "synth.heavy_stride",
        LocomotionStyle::WoundedLimp => "synth.wounded_limp",
        LocomotionStyle::CrouchWalk => "synth.crouch_walk",
    }
}

impl Gait {
    pub(super) fn new(
        style: LocomotionStyle,
        request: &SynthRequest,
        fatigue: f32,
        jitter: &mut Jitter,
    ) -> Self {
        let (cycle_s, amp, bias, base, swing, stance, arm_amp, elbow, lean, bob, sway) =
            gait_row(style);
        let vary = jitter.around_one(0.05);
        let tired = 1.0 - 0.3 * fatigue;
        let limp = style == LocomotionStyle::WoundedLimp;
        let held = two_handed(request.weapon);
        let mut upper = Params::zero();
        upper.set(SPINE_PITCH, lean + 8.0 * fatigue);
        upper.set(HEAD_PITCH, -0.6 * lean + 6.0 * fatigue);
        for side in SIDES {
            upper.set_arm(side, Arm::Down, 76.0);
            upper.set_arm(side, Arm::Across, 4.0);
            upper.set_leg(side, Leg::Abduct, 3.0);
        }
        if held {
            arm(&mut upper, R, 64.0, 34.0, 16.0, 78.0 - elbow);
            couple_off_hand(&mut upper);
        }
        let posture = match request.posture {
            Posture::Crouched | Posture::Sneaking => posture_delta(request.posture),
            Posture::Standing | Posture::Prone => Params::zero(),
        };
        Self {
            cycle_s: cycle_s * (1.0 + 0.25 * fatigue) * vary,
            thigh_amp: if limp {
                [amp * tired, amp * 0.45 * tired]
            } else {
                [amp * tired; 2]
            },
            thigh_bias: bias,
            knee_base: base,
            knee_swing: if limp {
                [swing, swing * 0.4]
            } else {
                [swing * tired; 2]
            },
            knee_stance: stance,
            toe_up: 10.0,
            push_off: if limp { 6.0 } else { 14.0 },
            arm_amp: if held { arm_amp * 0.2 } else { arm_amp * tired },
            elbow,
            bob,
            sway,
            pelvis_yaw: 0.25 * amp,
            pelvis_roll: if limp { 5.0 } else { 3.0 },
            upper: upper.plus(&posture),
        }
    }

    /// Hip heights the planted foot slides back each second at cycle time `duration_s`.
    pub(super) fn planted_speed(&self, duration_s: f32) -> f32 {
        let reach = 0.853;
        let amp = (self.thigh_amp[0] + self.thigh_amp[1]) * 0.5;
        let stride = reach
            * ((self.thigh_bias + amp).to_radians().sin()
                - (self.thigh_bias - amp).to_radians().sin());
        stride / (duration_s * 0.5)
    }

    /// A leg's own phase (0 to 1, swing first): the right half a cycle after the left.
    fn leg_phase(share: f32, side: Side) -> f32 {
        let offset = match side {
            Side::Left => 0.25,
            Side::Right => 0.75,
        };
        (share + offset).rem_euclid(1.0)
    }

    pub(super) fn phases(&self, share: f32) -> FootPhases {
        let phase = |side| {
            let psi = Self::leg_phase(share, side);
            if psi < 0.5 {
                FootPhase::Swing {
                    progress: psi / 0.5,
                }
            } else {
                FootPhase::Stance {
                    progress: (psi - 0.5) / 0.5,
                }
            }
        };
        FootPhases {
            left: phase(L),
            right: phase(R),
        }
    }

    pub(super) fn at(&self, share: f32) -> Params {
        let mut params = self.upper;
        params.set(FOOT_FLATTEN, 1.0);
        for (index, side) in SIDES.into_iter().enumerate() {
            let psi = Self::leg_phase(share, side);
            let swing_angle = TAU * psi;
            params.add_leg(
                side,
                Leg::Thigh,
                self.thigh_bias - self.thigh_amp[index] * swing_angle.cos(),
            );
            let (knee, foot) = if psi < 0.5 {
                let bump = (PI * psi / 0.5).sin().powi(2);
                (self.knee_swing[index] * bump, -self.toe_up * bump)
            } else {
                let s = (psi - 0.5) / 0.5;
                let bump = (PI * s).sin().powi(2);
                let push = if s > 0.7 {
                    (PI * (s - 0.7) / 0.3).sin().powi(2)
                } else {
                    0.0
                };
                (self.knee_stance * bump, self.push_off * push)
            };
            params.add_leg(side, Leg::Knee, self.knee_base + knee);
            params.add_leg(side, Leg::Foot, foot);
            // The arm swings with the opposite leg: forward while this thigh is back.
            let swing = swing_angle.cos();
            params.add_arm(side, Arm::Forward, 6.0 + self.arm_amp * swing);
            params.add_arm(side, Arm::Elbow, self.elbow + 10.0 * (1.0 + swing) * 0.5);
        }
        let left = TAU * Self::leg_phase(share, L);
        let left_forward = -left.cos();
        params.add(HIPS_YAW, -self.pelvis_yaw * left_forward);
        params.add(SPINE_YAW, 1.6 * self.pelvis_yaw * left_forward);
        params.add(HEAD_YAW, -0.6 * self.pelvis_yaw * left_forward);
        params.add(HIPS_SIDE, self.sway * (left - PI).sin());
        params.add(HIPS_DROP, self.bob * (2.0 * left).cos());
        params.add(HIPS_ROLL, -self.pelvis_roll * left.sin());
        params.add(SPINE_ROLL, 0.5 * self.pelvis_roll * left.sin());
        params
    }
}
