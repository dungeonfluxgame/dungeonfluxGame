use df_rig::{
    ELBOW_MAX_FLEXION_DEG, KNEE_MAX_FLEXION_DEG, Quat, StandardBone, StandardClip, StandardPose,
    Vec3, WeaponClass, enforce_humanoid_limits,
};

use crate::body::BodyProportions;
use crate::foot_placement::FootPhase;
use crate::rotation::rotation_vector;
use crate::synth::{
    AnimKind, AttackStyle, ConditionStyle, DefenseStyle, Handedness, LocomotionStyle, Posture,
    SpellStyle, SynthRequest, UtilityStyle, synth_pose, synthesize,
};

pub(crate) fn frames(clip: &StandardClip) -> Vec<StandardPose> {
    let count = (clip.duration_s() / clip.frame_s()).round() as usize + 1;
    (0..count)
        .map(|frame| clip.sample(frame as f32 * clip.frame_s(), false))
        .collect()
}

/// `bone`'s fold about `axis` (degrees) and the rest of its turn off that hinge (degrees).
pub(crate) fn hinge_fold_and_off_deg(
    pose: &StandardPose,
    bone: StandardBone,
    axis: Vec3,
) -> (f32, f32) {
    let turn = pose.rotation(bone);
    let sign = if turn.w < 0.0 { -1.0 } else { 1.0 };
    let along = Vec3::new(turn.x, turn.y, turn.z).dot(axis) * sign;
    let fold = 2.0 * along.atan2(turn.w * sign);
    let pure = Quat::from_axis_angle(axis, fold);
    (fold.to_degrees(), turn.angle_to(pure).to_degrees())
}

pub(crate) const HINGES: [(StandardBone, Vec3, f32); 4] = [
    (
        StandardBone::LeftLowerLeg,
        Vec3::new(1.0, 0.0, 0.0),
        KNEE_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::RightLowerLeg,
        Vec3::new(1.0, 0.0, 0.0),
        KNEE_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::LeftLowerArm,
        Vec3::new(0.0, -1.0, 0.0),
        ELBOW_MAX_FLEXION_DEG,
    ),
    (
        StandardBone::RightLowerArm,
        Vec3::new(0.0, 1.0, 0.0),
        ELBOW_MAX_FLEXION_DEG,
    ),
];

pub(crate) fn largest_step_deg(from: &StandardPose, to: &StandardPose) -> f32 {
    StandardBone::ALL
        .iter()
        .map(|bone| {
            from.rotation(*bone)
                .angle_to(to.rotation(*bone))
                .to_degrees()
        })
        .fold(0.0, f32::max)
}

fn every_kind() -> Vec<AnimKind> {
    let mut kinds = vec![
        AnimKind::IdleGuard,
        AnimKind::LookAt {
            target_dir_local: Vec3::new(0.6, 0.3, 1.0),
        },
        AnimKind::LookAt {
            target_dir_local: Vec3::new(-1.0, -0.2, 0.3),
        },
    ];
    kinds.extend(
        [
            LocomotionStyle::Walk,
            LocomotionStyle::Jog,
            LocomotionStyle::Sprint,
            LocomotionStyle::Sneak,
            LocomotionStyle::HeavyStride,
            LocomotionStyle::WoundedLimp,
            LocomotionStyle::CrouchWalk,
        ]
        .map(AnimKind::Locomotion),
    );
    kinds.extend(
        [
            Posture::Standing,
            Posture::Crouched,
            Posture::Sneaking,
            Posture::Prone,
        ]
        .map(AnimKind::PostureBias),
    );
    kinds.extend(
        [
            AttackStyle::HorizontalSlash,
            AttackStyle::OverheadCleave,
            AttackStyle::LungingThrust,
            AttackStyle::DualFlurry,
            AttackStyle::ShieldBash,
            AttackStyle::BowDrawLoose,
            AttackStyle::CrossbowAimFire,
            AttackStyle::ThrowWeapon,
            AttackStyle::TwoHandedSwing,
            AttackStyle::UnarmedStrike,
            AttackStyle::Kick,
            AttackStyle::Grapple,
            AttackStyle::Shove,
            AttackStyle::OpportunityStrike,
        ]
        .map(AnimKind::Attack),
    );
    kinds.extend(
        [
            SpellStyle::ArcaneBolt,
            SpellStyle::DivineSmite,
            SpellStyle::ChannelAura,
            SpellStyle::HealHands,
            SpellStyle::BardInspire,
            SpellStyle::TouchSpell,
            SpellStyle::ConeSweep,
            SpellStyle::CounterGesture,
        ]
        .map(AnimKind::SpellCast),
    );
    kinds.extend(
        [
            DefenseStyle::Parry,
            DefenseStyle::ShieldBlock,
            DefenseStyle::SidestepDodge,
            DefenseStyle::DirectionalFlinch {
                dir_xz: [0.0, -1.0],
            },
            DefenseStyle::DirectionalFlinch { dir_xz: [0.7, 0.7] },
            DefenseStyle::Collapse,
            DefenseStyle::GetUpFromProne,
            DefenseStyle::VictoryCelebrate,
            DefenseStyle::TwoHandParry,
            DefenseStyle::Duck,
            DefenseStyle::Backstep,
            DefenseStyle::RollDodge,
            DefenseStyle::Brace,
            DefenseStyle::HeavyStagger {
                dir_xz: [0.0, -1.0],
            },
            DefenseStyle::HeavyStagger { dir_xz: [1.0, 0.2] },
            DefenseStyle::Knockdown,
            DefenseStyle::GetUpFromBack,
        ]
        .map(AnimKind::DefenseAndReaction),
    );
    kinds.extend(
        [
            ConditionStyle::ConcentrationHold,
            ConditionStyle::DodgeGuard,
            ConditionStyle::ProneHold,
            ConditionStyle::SupineHold,
            ConditionStyle::ProneCrawl,
            ConditionStyle::StunnedSway,
            ConditionStyle::Cower,
            ConditionStyle::RestrainedStruggle,
        ]
        .map(AnimKind::Condition),
    );
    kinds.extend(
        [
            UtilityStyle::Stabilize,
            UtilityStyle::DrinkPotion,
            UtilityStyle::PickUp,
            UtilityStyle::Interact,
            UtilityStyle::HelpPoint,
            UtilityStyle::Search,
            UtilityStyle::Taunt,
        ]
        .map(AnimKind::Utility),
    );
    kinds
}

fn requests() -> Vec<SynthRequest> {
    let weapons = [
        WeaponClass::OneHandedBlade,
        WeaponClass::TwoHandedHafted,
        WeaponClass::Bow,
        WeaponClass::Shield,
        WeaponClass::Polearm,
    ];
    let mut requests = Vec::new();
    for kind in every_kind() {
        for (index, weapon) in weapons.into_iter().enumerate() {
            let mut request = SynthRequest::new(kind);
            request.weapon = weapon;
            request.seed = index as u64 * 7 + 1;
            request.handedness = if index % 2 == 0 {
                Handedness::Right
            } else {
                Handedness::Left
            };
            request.fatigue = if index == 3 { 0.6 } else { 0.0 };
            requests.push(request);
        }
    }
    requests
}

#[test]
fn every_synthesized_kind_keeps_human_joints_and_never_snaps() {
    for request in requests() {
        let synth = synthesize(&request).expect("synthesizes");
        let poses = frames(&synth.clip);
        assert!(
            poses.len() >= 10,
            "{:?}: only {} frames",
            request.kind,
            poses.len()
        );
        for (index, pose) in poses.iter().enumerate() {
            for bone in StandardBone::ALL {
                let turn = pose.rotation(bone);
                let length = turn.dot(turn).sqrt();
                assert!(
                    turn.to_array().iter().all(|value| value.is_finite())
                        && (length - 1.0).abs() < 1e-3,
                    "{:?} frame {index}: {bone:?} is not a unit turn",
                    request.kind
                );
            }
            for (bone, axis, most) in HINGES {
                let (fold, off) = hinge_fold_and_off_deg(pose, bone, axis);
                assert!(
                    (-1e-3..=most + 1e-3).contains(&fold),
                    "{:?} frame {index}: {bone:?} folds {fold} degrees",
                    request.kind
                );
                assert!(
                    off < 0.2,
                    "{:?}: {bone:?} {off} degrees off its hinge",
                    request.kind
                );
            }
            for clavicle in [StandardBone::LeftShoulder, StandardBone::RightShoulder] {
                let raised = pose
                    .rotation(clavicle)
                    .angle_to(Quat::IDENTITY)
                    .to_degrees();
                assert!(
                    raised <= 14.0,
                    "{:?}: {clavicle:?} hunched {raised}",
                    request.kind
                );
            }
            let mut guarded = pose.clone();
            enforce_humanoid_limits(&mut guarded);
            for bone in StandardBone::ALL {
                let moved = pose
                    .rotation(bone)
                    .angle_to(guarded.rotation(bone))
                    .to_degrees();
                assert!(
                    moved < 0.2,
                    "{:?}: limits move {bone:?} {moved}",
                    request.kind
                );
            }
        }
        for (index, pair) in poses.windows(2).enumerate() {
            let step = largest_step_deg(&pair[0], &pair[1]);
            assert!(
                step < 35.0,
                "{:?} ({:?}) snaps {step} degrees at frame {index}",
                request.kind,
                request.weapon
            );
        }
        if let Some(impact_s) = synth.impact_s {
            assert!(!synth.looping);
            assert!((0.0..=synth.clip.duration_s()).contains(&impact_s));
        }
    }
}

#[test]
fn looping_kinds_close_their_seams_with_matching_velocity() {
    for request in requests() {
        let synth = synthesize(&request).expect("synthesizes");
        if !synth.looping {
            continue;
        }
        let poses = frames(&synth.clip);
        let last = poses.len() - 1;
        assert!(
            largest_step_deg(&poses[0], &poses[last]) < 0.2,
            "{:?}: the loop's ends differ",
            request.kind
        );
        let velocity = |from: &StandardPose, to: &StandardPose, bone: StandardBone| {
            rotation_vector(to.rotation(bone) * from.rotation(bone).inverse())
        };
        for bone in StandardBone::ALL {
            let interior = poses
                .windows(3)
                .map(|w| {
                    (velocity(&w[1], &w[2], bone) - velocity(&w[0], &w[1], bone))
                        .length()
                        .to_degrees()
                })
                .fold(0.0, f32::max);
            let seam = (velocity(&poses[0], &poses[1], bone)
                - velocity(&poses[last - 1], &poses[last], bone))
            .length()
            .to_degrees();
            assert!(
                seam <= 1.5 * interior + 0.2,
                "{:?}: {bone:?} velocity jumps {seam} at the seam (interior {interior})",
                request.kind
            );
        }
    }
}

#[test]
fn idle_guard_is_calm_broad_shouldered_and_weapon_aware() {
    let mut shapes = Vec::new();
    for weapon in [
        WeaponClass::OneHandedBlade,
        WeaponClass::TwoHandedBlade,
        WeaponClass::Bow,
        WeaponClass::Crossbow,
        WeaponClass::Wand,
        WeaponClass::Shield,
    ] {
        let mut request = SynthRequest::new(AnimKind::IdleGuard);
        request.weapon = weapon;
        let poses = frames(&synthesize(&request).unwrap().clip);
        for pair in poses.windows(2) {
            let step = largest_step_deg(&pair[0], &pair[1]);
            assert!(step <= 1.2, "{weapon:?} idle steps {step} degrees a frame");
        }
        for arm in [StandardBone::LeftUpperArm, StandardBone::RightUpperArm] {
            let sway = poses
                .iter()
                .map(|pose| {
                    pose.rotation(arm)
                        .angle_to(poses[0].rotation(arm))
                        .to_degrees()
                })
                .fold(0.0, f32::max);
            assert!(sway <= 10.0, "{weapon:?} {arm:?} sways {sway} degrees");
        }
        shapes.push(poses[0].rotation(StandardBone::RightUpperArm));
    }
    for (index, a) in shapes.iter().enumerate() {
        for b in &shapes[index + 1..] {
            assert!(a.angle_to(*b) > 1e-3, "two weapons share one guard");
        }
    }
}

#[test]
fn synthesis_is_deterministic_by_seed() {
    let mut request = SynthRequest::new(AnimKind::IdleGuard);
    request.seed = 42;
    let first = synthesize(&request).unwrap().clip.to_json();
    assert_eq!(first, synthesize(&request).unwrap().clip.to_json());
    request.seed = 43;
    assert_ne!(first, synthesize(&request).unwrap().clip.to_json());
    let stream = synth_pose(&request, 0.7);
    let again = synth_pose(&request, 0.7);
    assert_eq!(stream, again);
}

#[test]
fn locomotion_carries_alternating_foot_phases_and_a_planted_speed() {
    for style in [
        LocomotionStyle::Walk,
        LocomotionStyle::Jog,
        LocomotionStyle::Sprint,
        LocomotionStyle::CrouchWalk,
    ] {
        let synth = synthesize(&SynthRequest::new(AnimKind::Locomotion(style))).unwrap();
        assert_eq!(synth.foot_phases.len(), frames(&synth.clip).len());
        let speed = synth.clip.planted_speed_hip_heights_per_s().expect("walks");
        assert!(speed > 0.1, "{style:?} plants at {speed}");
        let swings = |left: bool| {
            synth
                .foot_phases
                .iter()
                .filter(|phases| {
                    let phase = if left { phases.left } else { phases.right };
                    matches!(phase, FootPhase::Swing { .. })
                })
                .count()
        };
        assert!(swings(true) > 0 && swings(false) > 0);
        assert!(
            synth
                .foot_phases
                .iter()
                .all(|phases| phases.left.is_stance() || phases.right.is_stance()),
            "{style:?} flies"
        );
    }
}

#[test]
fn left_handed_requests_mirror_the_right_handed_motion() {
    let mut request = SynthRequest::new(AnimKind::Attack(AttackStyle::HorizontalSlash));
    let right = synth_pose(&request, 0.5);
    request.handedness = Handedness::Left;
    let left = synth_pose(&request, 0.5);
    let r = right.rotation(StandardBone::RightUpperArm);
    let l = left.rotation(StandardBone::LeftUpperArm);
    let mirrored = Quat {
        x: r.x,
        y: -r.y,
        z: -r.z,
        w: r.w,
    };
    assert!(l.angle_to(mirrored) < 2e-3);
    assert!((left.hips_travel().x + right.hips_travel().x).abs() < 1e-6);
}

/// No synthesized motion puts a joint into the ground or lifts the whole body off it: lying,
/// sitting, kneeling and rolling bodies rest on the floor.
#[test]
fn every_synthesized_kind_stays_on_the_ground() {
    let body = BodyProportions::standard(1.0);
    let mut failures = Vec::new();
    for request in requests() {
        let synth = synthesize(&request).expect("synthesizes");
        let lowest: Vec<f32> = frames(&synth.clip)
            .iter()
            .map(|pose| {
                let joints = body.joint_positions(pose);
                joints.iter().map(|joint| joint.y).fold(f32::MAX, f32::min)
            })
            .collect();
        let (sunk, floated) = (
            lowest.iter().copied().fold(f32::MAX, f32::min),
            lowest.iter().copied().fold(f32::MIN, f32::max),
        );
        if sunk < -0.07 || floated > 0.2 {
            failures.push(format!(
                "{:?} ({:?}): the lowest joint goes from {sunk:.3} to {floated:.3} hip heights up",
                request.kind, request.weapon
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
