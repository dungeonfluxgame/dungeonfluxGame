//! [`KeelMotionBlender`]: the production [`MotionBlender`] over `sylphx-keel-anim`'s
//! `Inertializer`, `additive_skeleton_poses` and `blend_skeleton_poses_weighted`. A
//! [`StandardPose`] becomes a Keel skeleton pose of one sample per standard bone (its rotation,
//! and on the hips their travel as the translation); no Keel type leaves this file.

use keel_anim::{
    Inertializer, SkeletonPose, TransformSample, additive_skeleton_poses,
    blend_skeleton_poses_weighted,
};

use super::{MotionBackend, MotionBlender, MotionTransition};
use crate::math::{Quat, Vec3};
use crate::pose::StandardPose;
use crate::skeleton::StandardBone;

/// The production motion blender (see the module).
#[derive(Debug, Clone, Copy, Default)]
pub struct KeelMotionBlender;

impl MotionBlender for KeelMotionBlender {
    fn backend(&self) -> MotionBackend {
        MotionBackend::Keel
    }

    fn inertialize(
        &self,
        transition: &MotionTransition<'_>,
        elapsed_s: f32,
        pose: &mut StandardPose,
    ) {
        let mut inertializer = Inertializer::new();
        inertializer.begin(
            transition.frame_s,
            &samples(transition.from_prev),
            &samples(transition.from),
            &samples(transition.to),
            &samples(transition.to_next),
            transition.duration_s,
        );
        inertializer.advance(elapsed_s.max(0.0));
        let mut out = samples(pose);
        inertializer.apply(&mut out);
        *pose = standard(&out);
    }

    fn add_layer(
        &self,
        base: &mut StandardPose,
        additive: &StandardPose,
        reference: &StandardPose,
        weight: f32,
    ) {
        let layered = additive_skeleton_poses(
            &skeleton(base),
            &skeleton(additive),
            &skeleton(reference),
            weight,
        );
        *base = standard(&layered.locals);
    }

    fn blend(&self, parts: &[(&StandardPose, f32)]) -> StandardPose {
        let parts: Vec<(SkeletonPose, f32)> = parts
            .iter()
            .map(|(pose, weight)| (skeleton(pose), *weight))
            .collect();
        standard(&blend_skeleton_poses_weighted(&parts).locals)
    }
}

/// `pose` as one Keel sample per standard bone.
fn samples(pose: &StandardPose) -> Vec<TransformSample> {
    StandardBone::ALL
        .iter()
        .map(|&bone| TransformSample {
            translation: if bone == StandardBone::Hips {
                pose.hips_travel().to_array()
            } else {
                [0.0; 3]
            },
            rotation: pose.rotation(bone).to_array(),
            scale: [1.0; 3],
        })
        .collect()
}

fn skeleton(pose: &StandardPose) -> SkeletonPose {
    SkeletonPose {
        locals: samples(pose),
    }
}

/// The standard pose of one Keel sample per standard bone (missing samples rest).
fn standard(samples: &[TransformSample]) -> StandardPose {
    let mut pose = StandardPose::REST;
    for (&bone, sample) in StandardBone::ALL.iter().zip(samples) {
        pose.set_rotation(bone, Quat::from_array(sample.rotation));
        if bone == StandardBone::Hips {
            pose.set_hips_travel(Vec3::from_array(sample.translation));
        }
    }
    pose
}
