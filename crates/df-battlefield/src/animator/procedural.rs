//! Procedural base stances, fallback actions, hit reactions, and expressive overlays.

use df_rig::{Quat, StandardBone, StandardPose, Vec3};

use crate::motion::LUNGE_MS;

use super::math::{
    ARM_BONES, LEGS, X, Y, Z, about, body_turn, ease, ease_window, idle_phase_ms, slerp_bones,
};

/// How long the procedural strike lasts: the lunge it goes with.
pub const STRIKE_MS: f64 = LUNGE_MS;
/// How long the procedural flinch lasts.
pub const FLINCH_MS: f64 = 400.0;
/// How long a figure takes to collapse and lie down, or to stand up.
pub const LIE_MS: f64 = 900.0;
/// The share of the strike at which the blow lands.
pub(crate) const STRIKE_BLOW_SHARE: f32 = 0.6;
/// The share of a fall spent buckling at the knees before the body tips back.
const BUCKLE_SHARE: f32 = 0.35;
/// How far the knees bend at the deepest of the buckle, and as the figure lies at rest.
const BUCKLE_KNEE_RADIANS: f32 = 1.1;
const LYING_KNEE_RADIANS: f32 = 0.35;
/// One breath, and how far it lifts the chest.
const BREATH_PERIOD_MS: f64 = 3600.0;
const BREATH_RADIANS: f32 = 0.021;
/// How far the arms hang down from the T-pose when standing, and how far the elbows bend.
const ARMS_DOWN_RADIANS: f32 = 1.25;
const ELBOW_RADIANS: f32 = 0.25;

/// The rig standing as it was modelled, arms hanging at its sides, elbows a little bent.
pub fn stand(bind: &StandardPose) -> StandardPose {
    let mut pose = bind.clone();
    pose.set_rotation(StandardBone::LeftUpperArm, about(Z, -ARMS_DOWN_RADIANS));
    pose.set_rotation(StandardBone::RightUpperArm, about(Z, ARMS_DOWN_RADIANS));
    pose.set_rotation(StandardBone::LeftLowerArm, about(Y, -ELBOW_RADIANS));
    pose.set_rotation(StandardBone::RightLowerArm, about(Y, ELBOW_RADIANS));
    pose
}

/// Standing, breathing at `now_ms`.
pub(crate) fn breathe(bind: &StandardPose, now_ms: f64) -> StandardPose {
    let mut pose = stand(bind);
    let breath = (std::f64::consts::TAU * now_ms / BREATH_PERIOD_MS).sin() as f32;
    let lift = about(X, -BREATH_RADIANS * 0.5 * breath);
    pose.turn(StandardBone::Chest, lift);
    pose.turn(StandardBone::UpperChest, lift);
    pose
}

/// A weapon blow `along` of the way through (0 to 1), kept inside the joints' natural reach so the
/// skin never stretches: the right upper arm lifts forward to below shoulder height with
/// the elbow bent and the hand by the ear, the hips and spine turning back; then the arm chops
/// forward and down as the elbow straightens and the hips, spine and chest turn and lean into
/// the blow; then it settles back to standing.
pub(crate) fn strike(bind: &StandardPose, along: f32) -> StandardPose {
    let mut pose = stand(bind);
    let rest_arm = (
        pose.rotation(StandardBone::RightUpperArm),
        pose.rotation(StandardBone::RightLowerArm),
    );
    // Directions in the standing body's frame (+X left, +Y up, +Z ahead), whatever way the rig's
    // collarbone points: the upper arm ahead and a little out, 25 degrees below level (a lift
    // of about 65 degrees from hanging, mostly forward so sleeves and cloaks stay on the body),
    // the forearm up by the head.
    let shoulder = body_turn(&pose, StandardBone::RightShoulder);
    // On the way up the elbow bends first, the forearm ahead, so it only ever bends as an elbow
    // does.
    let lifting = arm_toward(
        shoulder,
        Vec3::new(-0.3, -0.8, 0.45),
        Vec3::new(-0.15, 0.05, 0.99),
    );
    let cocked = arm_toward(
        shoulder,
        Vec3::new(-0.2, -0.3, 0.65),
        Vec3::new(-0.1, 0.95, -0.2),
    );
    // Halfway down the forearm swings ahead of the elbow as it straightens.
    let chopping = arm_toward(
        shoulder,
        Vec3::new(-0.2, -0.45, 0.85),
        Vec3::new(-0.1, 0.3, 0.95),
    );
    // The upper arm about 40 degrees below level ahead, the forearm almost straight on from it.
    let struck = arm_toward(
        shoulder,
        Vec3::new(-0.15, -0.6, 0.78),
        Vec3::new(-0.05, -0.5, 0.86),
    );
    let between = |from: (Quat, Quat), to: (Quat, Quat), share: f32| {
        (from.0.slerp(to.0, share), from.1.slerp(to.1, share))
    };
    // The turn of the hips and spine about the vertical (+ brings the right shoulder ahead) and
    // the lean forward.
    let ((upper, lower), twist, lean) = if along < 0.4 {
        let share = ease(along / 0.4);
        let arm = if along < 0.2 {
            between(rest_arm, lifting, ease(along / 0.2))
        } else {
            between(lifting, cocked, ease((along - 0.2) / 0.2))
        };
        (arm, -0.16 * share, -0.04 * share)
    } else if along < STRIKE_BLOW_SHARE {
        let share = ease((along - 0.4) / (STRIKE_BLOW_SHARE - 0.4));
        let arm = if along < 0.5 {
            between(cocked, chopping, ease((along - 0.4) / 0.1))
        } else {
            between(
                chopping,
                struck,
                ease((along - 0.5) / (STRIKE_BLOW_SHARE - 0.5)),
            )
        };
        (arm, -0.16 + 0.32 * share, -0.04 + 0.16 * share)
    } else {
        let share = ease((along - STRIKE_BLOW_SHARE) / (1.0 - STRIKE_BLOW_SHARE));
        (
            between(struck, rest_arm, share),
            0.16 * (1.0 - share),
            0.12 * (1.0 - share),
        )
    };
    pose.set_rotation(StandardBone::RightUpperArm, upper);
    pose.set_rotation(StandardBone::RightLowerArm, lower);
    // The hips take a fifth of the turn, the legs kept where they stand; the spine and chest
    // the rest, with the lean.
    let hips = about(Y, twist * 0.2);
    pose.turn(StandardBone::Hips, hips);
    for leg in [StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg] {
        pose.turn(leg, hips.inverse());
    }
    let torso = about(Y, twist * 0.4) * about(X, lean * 0.5);
    pose.turn(StandardBone::Spine, torso);
    pose.turn(StandardBone::Chest, torso);
    pose
}

/// The right arm's rotations (upper, lower) that point its upper arm along `upper` and its
/// forearm along `forearm` in the body, below a collarbone turned `shoulder` in it, each the
/// shortest turn from rest so the arm never twists about itself.
fn arm_toward(shoulder: Quat, upper: Vec3, forearm: Vec3) -> (Quat, Quat) {
    let rest = StandardBone::RightUpperArm.rest_direction();
    let upper_turn = Quat::from_to(rest, shoulder.inverse().rotate(upper));
    let upper_turn_in_body = shoulder * upper_turn;
    let forearm_turn = Quat::from_to(
        StandardBone::RightLowerArm.rest_direction(),
        upper_turn_in_body.inverse().rotate(forearm),
    );
    (upper_turn, forearm_turn)
}

/// The source kicks one leg out straight above the head. Fold it under
/// the moving pelvis while keeping the asymmetry and side roll of the
/// imported pose. The rig's normal anatomical limits still run afterwards.
pub(crate) fn tuck_roll(pose: &mut StandardPose, t: f32) {
    use StandardBone::*;
    let gather = ease_window(t, 0.63, 0.25, 1.08, 0.23);
    for (thigh, knee, flex, draw) in [
        (LeftUpperLeg, LeftLowerLeg, 1.96, 0.16),
        (RightUpperLeg, RightLowerLeg, 1.89, 0.34),
    ] {
        let bend = pose.rotation(knee).angle_to(Quat::IDENTITY);
        let extra = (flex - bend).max(0.) * gather;
        pose.turn(knee, about(X, extra));
        pose.turn(thigh, about(X, -draw * gather));
    }
}

/// Lowers the pelvis and adds anatomical hip/knee/ankle/torso flexion so crouching blends
/// cleanly with idle, walking, attacking, and shielding while keeping boots grounded for IK.
pub(crate) fn apply_crouch(pose: &mut StandardPose, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let knee = 0.92 * w;
    let hip = knee * 0.56;
    for (thigh, shin, foot) in LEGS {
        pose.turn(thigh, about(X, -hip));
        pose.turn(shin, about(X, knee));
        pose.turn(foot, about(X, -(knee - hip)));
    }
    let reach = 0.5 * hip.cos() + 0.5 * (knee - hip).cos();
    let mut travel = pose.hips_travel();
    travel.y -= 1.0 - reach;
    pose.set_hips_travel(travel);
    pose.turn(StandardBone::Spine, about(X, 0.22 * w));
    pose.turn(StandardBone::Chest, about(X, 0.14 * w));
    pose.turn(StandardBone::Neck, about(X, -0.24 * w));
    pose.turn(StandardBone::Head, about(X, -0.10 * w));
}

/// How far into a fall the body tips back (0 to 1, eased): it buckles first.
pub(crate) fn tip_share(lie_share: f32) -> f32 {
    ease((lie_share - BUCKLE_SHARE) / (1.0 - BUCKLE_SHARE))
}

/// Fold into a low crouch under a friendly shot, keeping the ankles level.
/// The hip translation matches the loss of reach of the two leg segments.
pub fn duck(pose: &mut StandardPose, share: f32) {
    let mut drop = 0.;
    for (thigh, shin, foot) in LEGS {
        // The guard may already be in a deep lunge. Aim for an absolute
        // crouch, preserving knee room instead of folding the legs twice.
        let flex = pose.rotation(shin).angle_to(Quat::IDENTITY) * 0.5;
        let bend = (1.02 - flex).max(0.) * share;
        drop += 0.5 * (flex.cos() - (flex + bend).cos());
        pose.turn(thigh, about(X, -bend));
        pose.turn(shin, about(X, bend * 2.));
        pose.turn(foot, about(X, -bend));
    }
    let mut hips = pose.hips_travel();
    hips.y -= drop;
    pose.set_hips_travel(hips);
    pose.turn(StandardBone::Spine, about(Z, 0.26 * share));
    pose.turn(StandardBone::Spine, about(X, 0.49 * share));
    pose.turn(StandardBone::Chest, about(X, 0.32 * share));
    pose.turn(StandardBone::Neck, about(X, -0.09 * share));
}

/// A fall `share` of the way down (0 standing to 1 lying): the knees buckle and the hips sink
/// with the feet kept on the ground, the back and head slump, then as the body tips back the
/// knees ease to a slight bend it rests with.
pub(crate) fn collapse(pose: &mut StandardPose, share: f32) {
    let buckle = ease(share / BUCKLE_SHARE);
    let tip = tip_share(share);
    let knee = BUCKLE_KNEE_RADIANS * buckle * (1.0 - tip) + LYING_KNEE_RADIANS * tip;
    let hip = knee * 0.55;
    for (upper, lower, splay) in [
        (StandardBone::LeftUpperLeg, StandardBone::LeftLowerLeg, 1.0),
        (
            StandardBone::RightUpperLeg,
            StandardBone::RightLowerLeg,
            -1.0,
        ),
    ] {
        pose.turn(upper, about(X, -hip) * about(Z, splay * 0.06 * tip));
        pose.turn(lower, about(X, knee));
    }
    // The hips sink by what the bent legs no longer reach (each leg half the hips' height), so
    // the feet stay down; once tipped the figure lies on its back instead.
    let reach = 0.5 * hip.cos() + 0.5 * (knee - hip).cos();
    let mut travel = pose.hips_travel();
    travel.y -= (1.0 - reach) * (1.0 - tip);
    pose.set_hips_travel(travel);
    let slump = 0.22 * buckle * (1.0 - tip);
    pose.turn(StandardBone::Spine, about(X, slump));
    pose.turn(StandardBone::Chest, about(X, slump * 0.5));
    pose.turn(StandardBone::Head, about(X, 0.25 * buckle - 0.15 * tip));
    // The arms fall loose out from the sides as it lands.
    pose.turn(StandardBone::LeftUpperArm, about(Z, 0.35 * tip));
    pose.turn(StandardBone::RightUpperArm, about(Z, -0.35 * tip));
}

/// A recoil of the chest and head, `strength` from 0 to 1, laid over `pose`.
pub(crate) fn flinch(pose: &mut StandardPose, strength: f32) {
    pose.turn(StandardBone::Spine, about(X, -0.08 * strength));
    pose.turn(StandardBone::Chest, about(X, -0.15 * strength));
    pose.turn(StandardBone::Head, about(X, -0.2 * strength));
}

/// The second breath after contact. The planted pelvis and feet stay fixed.
pub(crate) fn settle_hit(pose: &mut StandardPose, age_ms: f32) {
    let weight = ease_window(age_ms, 215., 580., 1450., 1590.);
    if weight == 0. {
        return;
    }
    let shift = (age_ms * 0.0039).sin();
    pose.turn(
        StandardBone::Spine,
        about(X, weight * (0.13 + 0.05 * shift)),
    );
    pose.turn(StandardBone::Chest, about(Y, -0.18 * weight));
    pose.turn(StandardBone::Neck, about(X, weight * (0.18 - 0.12 * shift)));
    pose.turn(StandardBone::Head, about(Y, 0.16 * weight * shift));
}

/// Preserve the held guard across an imported full-body stagger, with a fast
/// rise and slow release. The animated trunk and legs carry the impact.
pub(crate) fn brace_for_hit(
    pose: &mut StandardPose,
    guard: Option<&StandardPose>,
    age_ms: f32,
    authored: bool,
) {
    let load = ease_window(age_ms, -12., 92., 430., 870.);
    if let Some(guard) = guard {
        use StandardBone::*;
        // Restrict the wide steps in the source take to a weight shift
        // around the planted guard. Retain the original head and spine motion.
        let brace = if authored {
            1. - ease((age_ms - 1450.) / 1050.)
        } else {
            load
        };
        if authored {
            // A fitted stagger can open with the torso already arched.
            // Transfer the weight from the standing guard before allowing
            // the clip to carry the head back. The impact accent is added
            // separately, on the flash clock.
            let recoil = ease((age_ms - 6.) / 138.);
            for joint in [Spine, Chest, Neck, Head] {
                pose.set_rotation(
                    joint,
                    guard.rotation(joint).slerp(pose.rotation(joint), recoil),
                );
            }
            let support = brace;
            pose.set_hips_travel(pose.hips_travel().lerp(guard.hips_travel(), support));
            slerp_bones(
                pose,
                guard,
                &[
                    Hips,
                    LeftUpperLeg,
                    RightUpperLeg,
                    LeftLowerLeg,
                    RightLowerLeg,
                    LeftFoot,
                    RightFoot,
                ],
                support,
            );
        }
        slerp_bones(pose, guard, &ARM_BONES, 0.93 * brace);
    }
    if !authored {
        // Let the impact read through a full stop and recovery even before a
        // damage cue arrives. Relax the arms against the ribcage on the return.
        let recoil = ease_window(age_ms, -8., 72., 206., 574.);
        flinch(pose, recoil * 1.62);
        pose.turn(StandardBone::RightUpperArm, about(X, 0.24 * recoil));
        pose.turn(StandardBone::LeftLowerArm, about(Y, -0.36 * recoil));
        pose.turn(StandardBone::Chest, about(Y, -0.24 * load));
        pose.turn(StandardBone::Spine, about(X, 0.26 * (load - recoil)));
    }
}

/// Keep the clip's weight transfer within the tactical square. Apply the
/// same smooth limit before, during and after the cue, including idle.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn on_square(pose: &mut StandardPose) {
    let hips = pose.hips_travel();
    let scale = 1. / (1. + (hips.x.hypot(hips.z) / 0.26).powi(2)).sqrt();
    pose.set_hips_travel(Vec3::new(hips.x * scale, hips.y, hips.z * scale));
}

/// One side of an unarmed gesture. Drop the upper arm, then rotate it
/// around its long axis to point the elbow. Flexion stays on its hinge.
pub(crate) fn gesture_arm(
    pose: &mut StandardPose,
    left: bool,
    [drop, lift, roll, flex]: [f32; 4],
    weight: f32,
) {
    use StandardBone::*;
    let (side, shoulder, upper, lower, palm) = if left {
        (-1., LeftShoulder, LeftUpperArm, LeftLowerArm, LeftHand)
    } else {
        (1., RightShoulder, RightUpperArm, RightLowerArm, RightHand)
    };
    for (joint, rotation) in [
        (shoulder, about(Y, side * (0.035 + 0.055 * lift))),
        (
            upper,
            about(X, -lift) * about(Z, side * drop) * about(X, roll),
        ),
        (lower, about(Y, side * flex)),
        (palm, about(Y, -side * 0.10)),
    ] {
        pose.set_rotation(joint, pose.rotation(joint).slerp(rotation, weight));
    }
}

pub(crate) fn portrait_gesture(pose: &mut StandardPose, id: &str, introducing: bool, t: f32) {
    use StandardBone::*;
    let archer = matches!(id, "hero_archer" | "skeleton_5");
    let rogue =
        id.starts_with("goblin") || matches!(id, "warband_vex" | "warband_kuro" | "assassin_7");
    let signal = (rogue && id.ends_with("_2"))
        || matches!(
            id,
            "hero_wizard" | "warband_iris" | "warband_orion" | "cultist_8" | "zombie_9"
        );
    let heavy = matches!(id, "hero_barbarian" | "ogre_3" | "berserker_1");
    let phase = idle_phase_ms(id) as f32 * 0.001;
    let breath = (t * 2.8 + phase).sin();
    let turn = ease((t - 0.08) / 0.76) - 0.42 * ease((t - 1.14) / 0.55);
    let rest = [1.31, -0.07 + 0.04 * breath, 0.22, 0.40 + 0.035 * breath];
    let (right, left, twist, nod, lean) = if introducing {
        if archer {
            // Check the bracer, then lift the eyes past the shoulder.
            // The gestures lead with opposite arms across the two heroes.
            (
                [1.19, 0.29 - 0.26 * turn, 0.54, 1.03 - 0.53 * turn],
                [1.19, 0.39 + 0.15 * turn, 0.76, 1.61 + 0.20 * turn],
                -0.42 + 0.23 * turn,
                0.34 - 0.47 * turn,
                0.02,
            )
        } else if heavy {
            // Settle the shoulders and lift the gaze without a raised fist.
            (
                rest,
                rest,
                -0.17 + 0.14 * turn,
                0.27 - 0.39 * turn,
                0.10 - 0.06 * turn,
            )
        } else if signal {
            // Signal the advance with a sideways glance and an open hand.
            (
                [1.18, -0.14, 0.35, 0.70],
                [1.25, 0.49 + 0.94 * turn, 0.18, 1.36 - 0.94 * turn],
                0.38 - 0.27 * turn,
                -0.15 + 0.23 * turn,
                0.23,
            )
        } else if rogue {
            // Hunch over the leading forearm and lift the chin.
            (
                [0.89, 0.36 + 0.12 * breath, 0.84, 1.28 + 0.32 * turn],
                [1.12, 0.05, 0.28, 0.72],
                -0.37 + 0.15 * turn,
                0.10 - 0.31 * turn,
                0.30 - 0.08 * turn,
            )
        } else {
            // Drive a bent fist up in front of the shoulder, then set the chin.
            (
                [
                    1.18 - 0.30 * turn,
                    0.46 + 0.77 * turn,
                    0.28,
                    1.23 + 0.39 * turn,
                ],
                [1.08, -0.10, 0.61, 0.93 + 0.11 * breath],
                0.34 - 0.36 * turn,
                0.24 - 0.31 * turn,
                0.07 - 0.15 * turn,
            )
        }
    } else {
        // Preserve the cued victory's weight transfer and footwork. Give
        // the archer a quiet acknowledgment, the other lead a single salute.
        let lift = ease_window(t, 0., 0.54, 1.17, 0.98);
        if archer {
            (
                [
                    1.30,
                    0.02 + 0.22 * lift,
                    0.25 + 0.51 * lift,
                    0.5 + 1.63 * lift,
                ],
                rest,
                -0.14 * lift,
                0.20 * (t * 5.).sin() * lift,
                -0.05 * lift,
            )
        } else {
            (
                [
                    1.22 - 0.49 * lift,
                    0.06 + 1.54 * lift,
                    0.18 + 0.16 * lift,
                    0.57 + 0.87 * lift,
                ],
                [1.24, -0.08, 0.37, 0.52 + 0.31 * lift],
                -0.23 * lift,
                -0.14 * lift,
                -0.09 * lift,
            )
        }
    };
    let weight = if introducing {
        1.
    } else {
        0.88 + 0.12 * ease(t / 0.26)
    };
    gesture_arm(pose, false, right, weight);
    gesture_arm(pose, true, left, weight);
    pose.turn(Spine, about(Y, 0.45 * twist) * about(X, 0.52 * lean));
    pose.turn(
        Chest,
        about(Y, 0.55 * twist) * about(X, 0.48 * lean + 0.026 * breath),
    );
    pose.turn(Neck, about(Y, -0.43 * twist) * about(X, -0.52 * lean));
    pose.turn(
        Head,
        about(Y, -0.37 * twist + 0.10 * breath) * about(X, nod),
    );
}

/// A held guard damps arm swing. Let the opposite shoulder advance with
/// the thigh and lean into faster travel, without moving the planted hips.
/// Use the actual gait angles so turns never drift out of phase.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn balance_stride(pose: &mut StandardPose, speed: f32, height: f32) {
    let drive = ease(speed / (height.max(0.5) * 1.9));
    if drive <= 0. {
        return;
    }
    let ahead = |leg| pose.rotation(leg).rotate(-Y).z;
    let stride = ahead(StandardBone::LeftUpperLeg) - ahead(StandardBone::RightUpperLeg);
    let twist = stride.clamp(-1., 1.) * drive * 0.135;
    let lean = drive * 0.112;
    for (bone, share) in [(StandardBone::Spine, 0.52), (StandardBone::Chest, 0.48)] {
        pose.turn(bone, about(Y, twist * share) * about(X, lean * share));
    }
    pose.turn(
        StandardBone::Neck,
        about(X, -lean * 0.82) * about(Y, -twist * 0.78),
    );
}

/// Shape the wind-up and follow-through from the machine's cued move.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn carry_cut(pose: &mut StandardPose, key: &str, seconds: f32) {
    // A compact body accent belongs before foot planting. Keep the root,
    // wrist and elbow rotations from the authored take. Ease into the cut
    // and let its momentum carry the shoulders past the contact pose.
    let arc = ease((seconds + 0.23) / 0.43) * 2. - 1.;
    let weight = ease_window(seconds, -0.45, 0.25, 0.16, 0.37);
    let (yaw, bend, roll) = match key {
        "strike_right_to_left" | "slash" => (0.34 * arc, 0.04, -0.10 * arc),
        "strike_left_to_right" => (-0.34 * arc, 0.04, 0.10 * arc),
        "strike_up" | "opportunity_strike" => (-0.19 * arc, -0.15 * arc, -0.13),
        "strike_down" | "overhead_strike" => (0.05, 0.19 * arc, 0.04),
        "thrust" => (0., 0.12 * (1. - arc * arc), 0.04),
        _ => return,
    };
    for (bone, share) in [(StandardBone::Spine, 0.42), (StandardBone::Chest, 0.58)] {
        let t = share * weight;
        pose.turn(
            bone,
            about(Y, yaw * t) * about(X, bend * t) * about(Z, roll * t),
        );
    }
    pose.turn(StandardBone::Neck, about(Y, -yaw * weight * 0.62));
}

/// Leave the leading hand to the fitted motion. Tuck the unoccupied arm
/// into a counterbalance instead of spreading it out at shoulder height.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn balance_strike(pose: &mut StandardPose, seconds: f32) {
    let weight = ease_window(seconds, -0.43, 0.34, 0.14, 0.46);
    let sweep = ease((seconds + 0.24) / 0.48);
    gesture_arm(
        pose,
        true,
        [0.95, 0.25 - 0.71 * sweep, 0.22, 1.17 - 0.38 * sweep],
        0.86 * weight,
    );
}
