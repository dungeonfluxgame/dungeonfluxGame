//! Ragdoll reflex target poses and continuous ground-writhing pose generator.
use std::f32::consts::TAU;

use df_rig::StandardPose;

use super::stance::{L, R, arm, both_arms, relaxed, set_both_legs};
use crate::ragdoll::ProtectivePose;
use crate::rotation::smoothstep;
use crate::synth::params::{
    Arm, HEAD_PITCH, HEAD_ROLL, HEAD_YAW, Leg, Params, SIDES, SPINE_PITCH, SPINE_ROLL, SPINE_YAW,
};

/// The protective pose a ragdoll's muscles reach for (see `ragdoll/reflex.rs`). Only the joints
/// between bodies matter: the hips' own turn and travel are the physics'.
pub(crate) fn protective_pose(pose: ProtectivePose) -> StandardPose {
    let mut params = relaxed();
    match pose {
        ProtectivePose::Relaxed => {}
        // Forearms up before the face, chin tucked, knees soft.
        ProtectivePose::Guard => {
            params.set(SPINE_PITCH, 22.0);
            params.set(HEAD_PITCH, 24.0);
            set_both_legs(&mut params, 18.0, 30.0);
            both_arms(&mut params, 40.0, 75.0, 34.0, 140.0);
        }
        // Arms out ahead with the wrists back, head up, knees soft to take the landing.
        ProtectivePose::Brace => {
            params.set(SPINE_PITCH, 10.0);
            params.set(HEAD_PITCH, -18.0);
            set_both_legs(&mut params, 28.0, 40.0);
            both_arms(&mut params, 50.0, 70.0, 0.0, 18.0);
            for side in SIDES {
                params.set_arm(side, Arm::Wrist, -35.0);
            }
        }
        // Lying on a side: a fetal ball, knees to the chest, forearms over the head.
        ProtectivePose::CurlSide => {
            params.set(SPINE_PITCH, 40.0);
            params.set(HEAD_PITCH, 36.0);
            set_both_legs(&mut params, 105.0, 128.0);
            both_arms(&mut params, 45.0, 95.0, 38.0, 145.0);
        }
        // Lying on the back: knees drawn half up, forearms crossed over the face, chin tucked.
        ProtectivePose::CurlBack => {
            params.set(SPINE_PITCH, 20.0);
            params.set(HEAD_PITCH, 28.0);
            params.set_leg(L, Leg::Thigh, 70.0);
            params.set_leg(L, Leg::Knee, 95.0);
            params.set_leg(R, Leg::Thigh, 45.0);
            params.set_leg(R, Leg::Knee, 70.0);
            both_arms(&mut params, 45.0, 95.0, 40.0, 140.0);
            for side in SIDES {
                params.set_leg(side, Leg::Abduct, 8.0);
            }
        }
        // Face down: legs long with one knee drawn a little out to the side, elbows out beside
        // the head and hands over it (never under the chest, where they would prop it up), face
        // turned aside off the ground.
        ProtectivePose::CurlFront => {
            params.set(SPINE_PITCH, 4.0);
            params.set(HEAD_PITCH, -12.0);
            params.set(HEAD_YAW, 50.0);
            params.set_leg(L, Leg::Thigh, 30.0);
            params.set_leg(L, Leg::Abduct, 22.0);
            params.set_leg(L, Leg::Knee, 50.0);
            params.set_leg(R, Leg::Thigh, 2.0);
            params.set_leg(R, Leg::Abduct, 6.0);
            params.set_leg(R, Leg::Knee, 8.0);
            both_arms(&mut params, 15.0, 20.0, 10.0, 140.0);
        }
    }
    params.build()
}

/// A body writhing in pain on the ground, `time_s` into it, `face_down` being how fully it lies
/// on its front, from none to all. Each arm turns between clutching the belly and covering the
/// head, each leg between drawn up and pushed out, and the back, head and hips arch, roll and
/// turn, every part on its own pair of unrelated slow rhythms so the motion never visibly
/// repeats. The writhing builds over its first 0.8 s; face down the legs move less and the trunk
/// twists, so the body tends to roll onto its side rather than push itself up onto its knees.
pub(crate) fn writhe_pose(time_s: f32, face_down: f32) -> StandardPose {
    // A value from 0 to 1 following two sine rhythms (in hertz) from `phase`.
    let wave = |slow: f32, fast: f32, phase: f32| {
        let mixed =
            (TAU * slow * time_s + phase).sin() + 0.6 * (TAU * fast * time_s + 1.7 * phase).sin();
        0.5 + 0.5 * mixed / 1.6
    };
    let swing = |slow: f32, fast: f32, phase: f32| 2.0 * wave(slow, fast, phase) - 1.0;
    let lerp = |from: f32, to: f32, share: f32| from + (to - from) * share;
    let face_down = face_down.clamp(0.0, 1.0);
    let rest = relaxed();
    let mut params = rest;
    params.set(SPINE_PITCH, lerp(4.0, 34.0, wave(0.35, 0.83, 0.0)));
    params.set(SPINE_ROLL, 18.0 * swing(0.27, 0.61, 1.1) + 25.0 * face_down);
    params.set(SPINE_YAW, 12.0 * swing(0.31, 0.73, 2.3));
    params.set(HEAD_PITCH, lerp(-15.0, 30.0, wave(0.5, 1.1, 0.4)));
    params.set(HEAD_YAW, 35.0 * swing(0.22, 0.57, 3.0));
    params.set(HEAD_ROLL, 15.0 * swing(0.4, 0.9, 1.9));
    for (side, arm_phase, leg_phase) in [(L, 0.0, 0.7), (R, 2.4, 3.6)] {
        // From clutching the belly (0) to covering the head (1).
        let reach = wave(0.45, 1.05, arm_phase);
        arm(
            &mut params,
            side,
            lerp(70.0, 40.0, reach),
            lerp(45.0, 100.0, reach),
            lerp(55.0, 30.0, reach),
            lerp(115.0, 145.0, reach),
        );
        params.set_arm(side, Arm::Wrist, 25.0 * swing(0.9, 1.7, arm_phase));
        // From pushed out (0) to drawn up (1); face down the legs only stir.
        let draw = wave(0.38, 0.95, leg_phase) * (1.0 - 0.7 * face_down);
        params.set_leg(side, Leg::Thigh, lerp(8.0, 85.0, draw));
        params.set_leg(side, Leg::Knee, lerp(12.0, 120.0, draw));
        params.set_leg(
            side,
            Leg::Abduct,
            6.0 + 10.0 * wave(0.29, 0.7, leg_phase + 1.0),
        );
        params.set_leg(side, Leg::Foot, 20.0 * swing(0.8, 1.6, leg_phase));
    }
    let build = smoothstep((time_s / 0.8).clamp(0.0, 1.0));
    Params::weighted(&[(&rest, 1.0 - build), (&params, build)]).build()
}
