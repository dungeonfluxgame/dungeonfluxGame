use df_rig::{StandardBone, StandardClip, StandardPose, Vec3, WeaponClass};

use crate::blend::{
    AnimLayer, AnimMixer, ClipPlayback, LayerBlendMode, LayerEnvelope, LayerSource,
};
use crate::blend_space::{BlendSpace1D, BlendSpace2D};
use crate::mask::BoneMask;
use crate::retime::{RetimeSpec, WeightClass};
use crate::synth::{
    AnimKind, AttackStyle, DefenseStyle, LocomotionStyle, Posture, SynthRequest, synthesize,
};
use crate::synth_tests::{HINGES, frames, hinge_fold_and_off_deg, largest_step_deg};

const DT_S: f32 = 1.0 / 30.0;

fn synth(kind: AnimKind) -> StandardClip {
    synthesize(&SynthRequest::new(kind)).unwrap().clip
}

fn shielded(kind: AnimKind) -> StandardClip {
    let mut request = SynthRequest::new(kind);
    request.weapon = WeaponClass::Shield;
    synthesize(&request).unwrap().clip
}

fn standing() -> StandardPose {
    synth(AnimKind::PostureBias(Posture::Standing)).sample(0.0, false)
}

#[test]
fn bone_masks_build_feather_invert_and_scale() {
    let feathered = BoneMask::FEATHERED_UPPER;
    assert_eq!(feathered.weight(StandardBone::Hips), 0.2);
    assert_eq!(feathered.weight(StandardBone::Spine), 0.5);
    assert_eq!(feathered.weight(StandardBone::Chest), 0.85);
    assert_eq!(feathered.weight(StandardBone::Head), 1.0);
    assert_eq!(feathered.weight(StandardBone::LeftHand), 1.0);
    assert_eq!(feathered.weight(StandardBone::LeftFoot), 0.0);
    assert_eq!(BoneMask::LOWER_BODY.weight(StandardBone::Hips), 1.0);
    assert_eq!(BoneMask::LEGS_ONLY.weight(StandardBone::Hips), 0.0);
    assert_eq!(BoneMask::RIGHT_ARM.weight(StandardBone::LeftHand), 0.0);
    let inverted = BoneMask::UPPER_BODY.invert();
    assert_eq!(inverted.weight(StandardBone::LeftFoot), 1.0);
    assert_eq!(inverted.weight(StandardBone::Head), 0.0);
    let scaled = BoneMask::HEAD_ONLY
        .scale(0.5)
        .with_bone(StandardBone::Chest, 2.0);
    assert_eq!(scaled.weight(StandardBone::Head), 0.5);
    assert_eq!(scaled.weight(StandardBone::Chest), 1.0);
}

#[test]
fn six_layers_merge_crouch_walk_shield_slash_look_and_flinch_smoothly() {
    let walk = synth(AnimKind::Locomotion(LocomotionStyle::Walk));
    let crouch = synth(AnimKind::PostureBias(Posture::Crouched)).sample(0.0, false);
    let shield = shielded(AnimKind::DefenseAndReaction(DefenseStyle::ShieldBlock));
    let slash = synth(AnimKind::Attack(AttackStyle::HorizontalSlash));
    let look = synth(AnimKind::LookAt {
        target_dir_local: Vec3::new(0.8, 0.2, 1.0),
    })
    .sample(0.0, false);
    let flinch = synth(AnimKind::DefenseAndReaction(
        DefenseStyle::DirectionalFlinch {
            dir_xz: [0.0, -1.0],
        },
    ));
    let reference = standing();

    let mut mixer = AnimMixer::default();
    let walk_layer = mixer.push(
        AnimLayer::new(
            "stair_walk",
            LayerSource::Clip(ClipPlayback::looping(walk.clone())),
        )
        .with_sync_group(1),
    );
    mixer.push(
        AnimLayer::new("crouch_bias", LayerSource::Pose(Box::new(crouch.clone())))
            .with_mode(LayerBlendMode::Additive)
            .with_mask(BoneMask::LOWER_BODY.with_bone(StandardBone::Spine, 1.0))
            .with_reference(reference.clone()),
    );
    let shield_layer = mixer.push(
        AnimLayer::new(
            "shield_brace",
            LayerSource::Clip(ClipPlayback::once(shield.clone())),
        )
        .with_mask(BoneMask::LEFT_ARM),
    );
    let slash_layer = mixer.push(
        AnimLayer::new(
            "right_arm_slash",
            LayerSource::Clip(ClipPlayback::once(slash.clone())),
        )
        .with_mask(BoneMask::RIGHT_ARM),
    );
    mixer.push(
        AnimLayer::new("look_at_target", LayerSource::Pose(Box::new(look.clone())))
            .with_mode(LayerBlendMode::Additive)
            .with_mask(BoneMask::HEAD_ONLY)
            .with_reference(reference.clone()),
    );
    let mut previous = mixer.advance(0.0);
    let mut poses = vec![previous.clone()];
    for frame in 1..=40 {
        if frame == 12 {
            mixer.push(
                AnimLayer::new(
                    "hit_flinch",
                    LayerSource::Clip(ClipPlayback::once(flinch.clone())),
                )
                .with_mode(LayerBlendMode::Inertialized { blend_s: 0.2 })
                .with_mask(BoneMask::SPINE_AND_HEAD.scale(0.6)),
            );
        }
        let pose = mixer.advance(DT_S);
        let step = largest_step_deg(&previous, &pose);
        assert!(step < 35.0, "frame {frame} snaps {step} degrees");
        for (bone, axis, most) in HINGES {
            let (fold, off) = hinge_fold_and_off_deg(&pose, bone, axis);
            assert!((-0.2..=most + 0.2).contains(&fold), "{bone:?} folds {fold}");
            assert!(off < 0.5, "{bone:?} {off} degrees off its hinge");
        }
        previous = pose.clone();
        poses.push(pose);
    }
    assert_eq!(mixer.layer_count(), 6);
    let time_s = 40.0 * DT_S;
    let last = poses.last().unwrap();
    // Masked overrides own their arms once faded in.
    let shield_now = shield.sample(time_s, false);
    let slash_now = slash.sample(time_s, false);
    for bone in [StandardBone::LeftUpperArm, StandardBone::LeftLowerArm] {
        assert!(last.rotation(bone).angle_to(shield_now.rotation(bone)) < 2e-3);
    }
    for bone in [StandardBone::RightUpperArm, StandardBone::RightLowerArm] {
        assert!(last.rotation(bone).angle_to(slash_now.rotation(bone)) < 2e-3);
    }
    // The additive crouch lowers the walking hips by the crouch's own drop.
    let walk_now = walk.sample(time_s, true);
    let drop = crouch.hips_travel().y - reference.hips_travel().y;
    assert!(drop < -0.2);
    assert!((last.hips_travel().y - (walk_now.hips_travel().y + drop)).abs() < 1e-3);
    // The look turns the head away from the walk's own.
    assert!(
        last.rotation(StandardBone::Head)
            .angle_to(walk_now.rotation(StandardBone::Head))
            > 0.1
    );
    assert!(mixer.layer(walk_layer).is_some());
    mixer.fade_out(shield_layer).unwrap();
    mixer.fade_out(slash_layer).unwrap();
    for _ in 0..10 {
        mixer.advance(DT_S);
    }
    assert_eq!(mixer.layer_count(), 4);
}

/// The largest frame-to-frame turn of a mixer that switches to `far` at frame 10 and again to
/// `near` at frame 13 (an interrupt mid-transition).
fn switch_steps(mode: LayerBlendMode) -> f32 {
    let near = standing();
    let far = synth(AnimKind::DefenseAndReaction(
        DefenseStyle::DirectionalFlinch { dir_xz: [1.0, 0.0] },
    ))
    .sample(0.13, false);
    let instant = LayerEnvelope {
        fade_in_s: 0.0,
        fade_out_s: 0.0,
    };
    let mut mixer = AnimMixer::default();
    let layer = mixer.push(
        AnimLayer::new("body", LayerSource::Pose(Box::new(near.clone())))
            .with_mode(mode)
            .with_envelope(instant),
    );
    let mut previous = mixer.advance(0.0);
    let mut largest = 0.0_f32;
    for frame in 1..40 {
        match frame {
            10 => mixer
                .swap_source(layer, LayerSource::Pose(Box::new(far.clone())))
                .unwrap(),
            13 => mixer
                .swap_source(layer, LayerSource::Pose(Box::new(near.clone())))
                .unwrap(),
            _ => {}
        }
        let pose = mixer.advance(DT_S);
        largest = largest.max(largest_step_deg(&previous, &pose));
        previous = pose;
    }
    let settled = mixer.advance(DT_S);
    assert!(
        largest_step_deg(&settled, &near) < 0.2,
        "the transition never lands"
    );
    largest
}

#[test]
fn inertialized_swaps_hide_pops_even_when_interrupted() {
    let popped = switch_steps(LayerBlendMode::Override);
    let smooth = switch_steps(LayerBlendMode::Inertialized { blend_s: 0.25 });
    assert!(popped > 15.0, "the plain swap only moves {popped}");
    assert!(
        smooth < popped * 0.4,
        "inertialized {smooth} against a {popped} pop"
    );
}

#[test]
fn sync_groups_lock_gaits_of_different_lengths_to_one_phase() {
    let walk = synth(AnimKind::Locomotion(LocomotionStyle::Walk));
    let jog = synth(AnimKind::Locomotion(LocomotionStyle::Jog));
    let mut mixer = AnimMixer::default();
    let lead = mixer.push(
        AnimLayer::new(
            "walk",
            LayerSource::Clip(ClipPlayback::looping(walk.clone())),
        )
        .with_sync_group(3),
    );
    let follow = mixer.push(
        AnimLayer::new("jog", LayerSource::Clip(ClipPlayback::looping(jog.clone())))
            .with_sync_group(3)
            .with_weight(0.4),
    );
    for _ in 0..47 {
        mixer.advance(DT_S);
    }
    let pose = mixer.advance(DT_S);
    let phase = (48.0 * DT_S / walk.duration_s()).rem_euclid(1.0);
    let expected = walk
        .sample(phase * walk.duration_s(), true)
        .blend(&jog.sample(phase * jog.duration_s(), true), 0.4);
    assert!(largest_step_deg(&pose, &expected) < 0.3);
    assert!(mixer.layer(lead).is_some() && mixer.layer(follow).is_some());
}

#[test]
fn blend_spaces_weight_their_samples_continuously() {
    let walk = synth(AnimKind::Locomotion(LocomotionStyle::Walk));
    let jog = synth(AnimKind::Locomotion(LocomotionStyle::Jog));
    let sprint = synth(AnimKind::Locomotion(LocomotionStyle::Sprint));
    let sneak = synth(AnimKind::Locomotion(LocomotionStyle::CrouchWalk));
    let line = BlendSpace1D::new(vec![
        (2.5, sprint.clone()),
        (0.5, walk.clone()),
        (1.5, jog.clone()),
    ])
    .unwrap();
    assert_eq!(line.weights(1.0), vec![0.5, 0.5, 0.0]);
    assert_eq!(line.weights(9.0), vec![0.0, 0.0, 1.0]);
    let exact = line.sample(1.5, 0.25);
    assert!(largest_step_deg(&exact, &jog.sample(0.25 * jog.duration_s(), true)) < 0.2);
    let mut previous = line.sample(0.5, 0.3);
    for step in 1..=40 {
        let pose = line.sample(0.5 + step as f32 * 0.05, 0.3);
        assert!(largest_step_deg(&previous, &pose) < 6.0);
        previous = pose;
    }
    let plane = BlendSpace2D::new(vec![
        ([0.0, 0.0], walk.clone()),
        ([0.0, 1.0], sneak),
        ([1.0, 0.0], jog),
    ])
    .unwrap();
    let weights = plane.weights([0.3, 0.4]);
    assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    assert!(weights.iter().all(|weight| *weight > 0.0));
    assert_eq!(plane.weights([0.0, 0.0]), vec![1.0, 0.0, 0.0]);
    let at_walk = plane.sample([0.0, 0.0], 0.6);
    assert!(largest_step_deg(&at_walk, &walk.sample(0.6 * walk.duration_s(), true)) < 0.2);
    assert!(BlendSpace1D::new(Vec::new()).is_err());
}

#[test]
fn retiming_locks_the_impact_frame_exactly_and_never_runs_backwards() {
    let cases = [
        (1.1, 0.616, 0.8, 0.5, WeightClass::Light),
        (1.1, 0.616, 1.6, 0.55, WeightClass::Medium),
        (1.4, 0.784, 1.2, 0.9, WeightClass::Heavy),
        (0.9, 0.2, 2.0, 1.4, WeightClass::Heavy),
    ];
    for (source_s, source_impact_s, target_s, target_impact_s, weight) in cases {
        let spec =
            RetimeSpec::lock_impact(source_s, source_impact_s, target_s, target_impact_s, weight)
                .unwrap();
        assert!((spec.source_time_s(target_impact_s) - source_impact_s).abs() < 1e-4);
        assert!(spec.source_time_s(0.0).abs() < 1e-6);
        assert!((spec.source_time_s(target_s) - source_s).abs() < 1e-4);
        let mut last = -1.0_f32;
        for sample in 0..=1000 {
            let time_s = spec.source_time_s(target_s * sample as f32 / 1000.0);
            assert!(
                time_s >= last - 1e-6,
                "{weight:?} runs backwards at {sample}"
            );
            last = time_s;
        }
    }
    let slash = synth(AnimKind::Attack(AttackStyle::HorizontalSlash));
    let impact_s = 0.56 * slash.duration_s();
    let spec = RetimeSpec::lock_impact(slash.duration_s(), impact_s, 1.5, 0.8, WeightClass::Heavy)
        .unwrap();
    let retimed = spec.apply(&slash, DT_S).unwrap();
    assert!((retimed.duration_s() - 1.5).abs() < 1e-3);
    let at_impact = retimed.sample(0.8, false);
    assert!(largest_step_deg(&at_impact, &slash.sample(impact_s, false)) < 0.2);
    let heavy_hold = spec.source_time_s(0.83) - spec.source_time_s(0.8);
    assert!(heavy_hold.abs() < 1e-4, "a heavy hit holds its impact");
    for (index, pair) in frames(&retimed).windows(2).enumerate() {
        let step = largest_step_deg(&pair[0], &pair[1]);
        assert!(
            step < 35.0,
            "the retimed slash snaps {step} degrees at frame {index}"
        );
    }
    assert!(RetimeSpec::lock_impact(1.0, 1.2, 1.0, 0.5, WeightClass::Light).is_err());
}
