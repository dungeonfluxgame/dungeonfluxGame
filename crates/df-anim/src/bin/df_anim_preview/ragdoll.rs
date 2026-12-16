use df_anim::{
    BodyProportions, RagdollBackend, RagdollMode, RagdollPose, RagdollReflex, RagdollSetup,
    RagdollSolver, TerrainSurface, create_ragdoll,
};
use df_rig::{Mat4, StandardPose, Transform, Vec3};

use crate::spec::{PushSpec, RagdollModeSpec, RagdollSpec};

/// A running ragdoll and how it is laid over the animation.
pub(crate) struct ActiveRagdoll {
    pub solver: Box<dyn RagdollSolver>,
    pub stagger: bool,
}

pub(crate) fn placed_at(at: Vec3, scale: f32) -> Mat4 {
    Transform {
        translation: at,
        scale: Vec3::splat(scale),
        ..Transform::IDENTITY
    }
    .matrix()
}

pub(crate) fn start_ragdoll(
    spec: &RagdollSpec,
    pose: &StandardPose,
    previous: Option<&StandardPose>,
    proportions: &BodyProportions,
    root: Vec3,
    frame_s: f32,
    surface: &dyn TerrainSurface,
) -> Result<ActiveRagdoll, String> {
    let placed = placed_at(root, 1.0);
    let now = RagdollPose::from_standard_pose(pose, proportions, &placed);
    let before =
        previous.map(|previous| RagdollPose::from_standard_pose(previous, proportions, &placed));
    let mode = match spec.mode {
        RagdollModeSpec::Collapse => RagdollMode::Collapse,
        RagdollModeSpec::Knockback | RagdollModeSpec::Blast => RagdollMode::Knockback,
        RagdollModeSpec::Stagger => RagdollMode::ActiveStagger {
            motor_stiffness: spec.motor_stiffness,
        },
    };
    let mut solver = create_ragdoll(
        spec.backend.into(),
        &RagdollSetup {
            pose: &now,
            previous: before.as_ref(),
            frame_s,
            mode,
            terrain: surface,
            reflex: spec.reflex()?,
        },
    )
    .map_err(|error| error.to_string())?;
    let impulse = Vec3::from_array(spec.impulse_ns);
    if impulse.length() > 0.0 {
        solver.apply_impulse(spec.body.into(), impulse);
    }
    if let Some(blast) = spec.blast {
        solver.apply_radial_blast(
            root + Vec3::from_array(blast.origin),
            blast.strength_ns,
            blast.radius_m,
        );
    }
    Ok(ActiveRagdoll {
        solver,
        stagger: spec.mode == RagdollModeSpec::Stagger,
    })
}

/// Hands a motion-machine figure to a Rapier knockback ragdoll from its last two frames.
pub(crate) fn start_machine_ragdoll(
    push: PushSpec,
    now_pose: &StandardPose,
    now_placed: &Mat4,
    before: Option<(&StandardPose, Mat4)>,
    proportions: &BodyProportions,
    frame_s: f32,
    surface: &dyn TerrainSurface,
) -> Result<Box<dyn RagdollSolver>, String> {
    let now = RagdollPose::from_standard_pose(now_pose, proportions, now_placed);
    let before =
        before.map(|(pose, placed)| RagdollPose::from_standard_pose(pose, proportions, &placed));
    let mut solver = create_ragdoll(
        RagdollBackend::Rapier,
        &RagdollSetup {
            pose: &now,
            previous: before.as_ref(),
            frame_s,
            mode: RagdollMode::Knockback,
            terrain: surface,
            reflex: RagdollReflex::Off,
        },
    )
    .map_err(|error| error.to_string())?;
    solver.apply_impulse(push.body.into(), Vec3::from_array(push.impulse_ns));
    Ok(solver)
}
