//! Attack step/advance root placement, stride & sole-contact foot IK, foot-solver handoff
//! blending, physical fall ragdoll stepping, and ground contact shadow disc emission.

use std::collections::BTreeMap;

use df_rig::{IkBackend, IkPose, Mat4, StandardBone, StandardPose, Transform, Vec3, WeaponClass};

use crate::animator::sole_contact::{Advance, AttackFeet};
use crate::animator::{Animator, Punch, figure_matrix, ground_lift};
use crate::battle_fall::Floor;
use crate::battle_stride::{Plant, Stride};
use crate::figures::Pose;
use crate::models::{AnimState, ClipEntry, ground_base};
use crate::motion_driver::MotionLibrary;
use crate::review::Review;
use crate::wire::GridView;

use super::super::{
    Character, Drawn, FOOT_HANDOFF_MS, FootHandoff, LEG_BONES, LoadoutState, ModelInput,
};

pub(super) struct AttackStep {
    pub(super) base: [f32; 3],
    pub(super) ground: Vec3,
    pub(super) heading: f32,
    pub(super) height_m: f32,
    pub(super) delta: f32,
    pub(super) missed: bool,
    pub(super) punch: Option<Punch>,
    pub(super) thrust: f32,
    pub(super) step_target: Option<[f32; 3]>,
    pub(super) advance: Option<Advance>,
    pub(super) can_step: bool,
    pub(super) placed: Mat4,
    pub(super) striking: bool,
}

#[allow(
    clippy::too_many_arguments,
    reason = "computes attack advance, punch timing, and root placement"
)]
pub(super) fn compute_attack_step(
    loadout_states: &mut BTreeMap<String, LoadoutState>,
    animator: &Animator,
    character: &Character,
    figure: &ModelInput<'_>,
    worlds: &[Mat4],
    class: Option<WeaponClass>,
    anim_state: AnimState,
    action_seq: u64,
    clip_time_s: Option<f32>,
    playing_clip: Option<&ClipEntry>,
    rolling: bool,
    square_m: f32,
    now_ms: f64,
) -> AttackStep {
    // A figure keeps its feet, or once fallen by a clip its back, on its base whatever
    // its clip's rig was; the procedural lying places itself.
    let mut base = figure.base;
    let striking = matches!(
        anim_state,
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
    );
    // Release metadata describes the source take. The table can hold
    // contact while waiting for the defender or a physical die.
    let delta = figure
        .contact
        .filter(|(seq, _)| *seq == action_seq)
        .map(|(_, at)| ((now_ms - at) * 0.001) as f32)
        .or_else(|| {
            clip_time_s
                .zip(playing_clip)
                .and_then(|(time, clip)| Some((time - clip.release_s?) / clip.speed))
        })
        .unwrap_or(-1.);

    let missed = figure
        .contact
        .filter(|(seq, _)| *seq == action_seq)
        .and(figure.attack_hit)
        .map_or_else(
            || loadout_states.get(figure.id).is_some_and(|s| s.missed),
            |hit| !hit,
        );
    let height_m = character.footing.height * character.scale;
    let mut step_target = figure.aim_target;
    let mut step_class = class;
    let mut punch = None;
    if let Some(state) = loadout_states.get_mut(figure.id) {
        if striking {
            if !state
                .step_target
                .is_some_and(|(seq, _, _)| seq == action_seq)
            {
                state.punch = None;
            }
            if class.is_none()
                && let Some((_, at)) = figure.contact.filter(|(seq, _)| *seq == action_seq)
                && let Some(motion) = animator.cued_move().or(state.active_attack_id.as_deref())
                && let Some(take) =
                    Punch::new(motion, at, figure.target_height.unwrap_or(height_m))
            {
                state.punch = Some(take);
            }
            if let Some((_, at, grip)) = state.step_target.filter(|(seq, _, _)| *seq == action_seq)
            {
                step_class = grip;
                step_target = Some(at);
            } else if let Some(at) = step_target {
                state.step_target = Some((action_seq, at, class));
            }
        }
        if let Some(take) = state.punch
            && (striking || anim_state == AnimState::Idle && now_ms >= take.at_ms)
            && (now_ms - take.at_ms) < 585.
            && figure.pose == Pose::Standing
            && !animator.off_feet()
        {
            punch = Some(take);
            step_target = state.step_target.map(|(_, point, _)| point);
        }
    }
    let delta = punch.map_or(delta, |take| ((now_ms - take.at_ms) * 0.001) as f32);
    let thrust = if striking || punch.is_some() {
        crate::animator::contact_share(delta)
    } else {
        0.
    };
    let heading = animator.heading().unwrap_or(figure.heading);
    let recovery = if anim_state == AnimState::Idle
        && figure.attack_hit.is_some()
        && figure.pose == Pose::Standing
        && !animator.off_feet()
        && let Some((seq, at)) = figure.contact
        && let Some((_, target, grip)) = loadout_states
            .get(figure.id)
            .and_then(|s| s.step_target)
            .filter(|(id, _, _)| *id == seq)
        && (0.0..f64::from(Advance::return_s(grip)) * 1000.).contains(&(now_ms - at))
    {
        step_class = grip;
        step_target = Some(target);
        Some(((now_ms - at) * 0.001) as f32)
    } else {
        None
    };
    let step_clock = recovery.unwrap_or(delta);
    let advance = if (striking || punch.is_some() || recovery.is_some())
        && figure.travel.is_none()
        && (-0.63..Advance::RETURN_S).contains(&step_clock)
        && let Some(at) = step_target
    {
        let gap = Vec3::new(at[0] - base[0], 0., at[2] - base[2]);
        let distance = if let Some(take) = punch {
            take.distance(gap, height_m)
        } else {
            Advance::distance(gap, height_m, step_class)
        };
        Some(Advance::attack(step_clock, distance, height_m, step_class))
    } else if figure.travel.is_none() && figure.pose == Pose::Standing && !figure.peaceful {
        animator.stagger_step(now_ms, height_m, heading)
    } else {
        None
    };
    if let Some(step) = &advance {
        base[0] += step.root.x;
        base[2] += step.root.z;
    }
    if rolling {
        let offset = animator.roll_offset(now_ms, height_m, square_m);
        base[0] += heading.sin() * offset;
        base[2] += heading.cos() * offset;
    }
    base = ground_base(figure.pose, figure.base, base);
    let ground = Vec3::from_array(base);
    if let Some(step) = &advance {
        base[1] += step.root.y;
    }
    let can_step =
        figure.pose == Pose::Standing && animator.lie_share() == 0. && !animator.off_feet();
    // During flight the ground is the path, not the lower airborne
    // sole. The stride solver owns the vertical correction.
    if animator.lie_share() == 0.0 && !(can_step && figure.travel.is_some()) {
        // On inversion the boots are the highest part of the
        // silhouette. Let the shoulder and back support the pose.
        let fallen = rolling || figure.pose != Pose::Standing;
        let lift = ground_lift(&character.profile, worlds, &character.footing, fallen);
        base[1] += lift * character.scale;
    }
    let placed = figure_matrix(
        base,
        heading,
        character.scale,
        &character.footing,
        animator.lie_share(),
    );
    AttackStep {
        base,
        ground,
        heading,
        height_m,
        delta,
        missed,
        punch,
        thrust,
        step_target,
        advance,
        can_step,
        placed,
        striking,
    }
}

pub(super) struct FootingResult {
    pub(super) base: [f32; 3],
    pub(super) placed: Mat4,
    pub(super) stride: Stride,
    pub(super) planted: Option<Plant>,
    pub(super) attack_feet: AttackFeet,
    pub(super) foot_handoff: FootHandoff,
    pub(super) planned_arc: Option<[f32; 2]>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "runs stride/sole-contact foot IK and handoff blending"
)]
pub(super) fn solve_footing(
    character: &Character,
    name: &str,
    figure: &ModelInput<'_>,
    animator: &Animator,
    pose: &StandardPose,
    step: &AttackStep,
    floor: &Floor<'_>,
    anim_state: AnimState,
    waiting_draw_some: bool,
    now_ms: f64,
    ik_backend: &IkBackend,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
    old_drawn: &mut BTreeMap<String, Drawn>,
) -> FootingResult {
    let rig = &character.model.rig;
    let mut base = step.base;
    let mut placed = step.placed;
    let mut stride = Stride::default();
    let mut planted = None;
    let mut attack_feet = AttackFeet::default();
    let mut foot_handoff = old_drawn
        .get(figure.id)
        .filter(|p| p.character == name)
        .map_or_else(FootHandoff::default, |p| p.foot_handoff);
    let advancing = step.advance.is_some();
    let mut planned_arc = None;
    if step.can_step
        && let Some(travel) = figure.travel
    {
        if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name) {
            stride = std::mem::take(&mut previous.stride);
        }
        let mut frame = df_anim::FootPlacementFrame {
            rig,
            profile: &character.profile,
            pose,
            figure_placed: placed,
            terrain: floor,
            phases: df_anim::FootPhases::STANDING,
            dt_s: 1. / 30.,
            stride_scale: 1.,
            off_feet: false,
        };
        frame.phases = animator
            .gait_phases()
            .unwrap_or_else(|| stride.phases(frame, worlds, step.height_m));
        let (solved, landing) = stride.solve(
            frame,
            now_ms,
            travel,
            locals,
            worlds,
            ik_backend.solver(),
            &character.footing,
            step.height_m,
            step.ground,
        );
        base[1] += solved.0[13] - placed.0[13];
        placed = solved;
        planted = landing;
    } else if step.can_step {
        let mut legs = IkPose {
            rig,
            profile: &character.profile,
            locals,
            worlds,
            placed,
        };
        if let Some(previous) = old_drawn.get_mut(figure.id).filter(|p| p.character == name) {
            attack_feet = std::mem::take(&mut previous.attack_feet);
        }
        let arc = if attack_feet.engaged(
            now_ms,
            Vec3::from_array(figure.base),
            step.height_m,
            anim_state,
            advancing || waiting_draw_some,
            animator.cued_move().is_some(),
        ) {
            let default_advance = crate::animator::sole_contact::Advance::default();
            let lift = attack_feet.plant(
                ik_backend.solver(),
                &mut legs,
                &character.footing,
                step.height_m,
                step.advance.as_ref().unwrap_or(&default_advance),
                &|x, z| floor.height(x, z),
            );
            if advancing {
                planned_arc = Some(lift);
            }
            lift
        } else {
            [0.; 2]
        };
        crate::animator::sole_contact::fit(
            ik_backend.solver(),
            &mut legs,
            &character.footing,
            step.height_m,
            step.ground.y,
            |x, z| floor.height(x, z),
            arc,
        );
        base[1] += legs.placed.0[13] - placed.0[13];
        placed = legs.placed;
    }
    if step.can_step {
        let used_stride = figure.travel.is_some();
        if foot_handoff.last_y.is_some() && foot_handoff.used_stride != used_stride {
            foot_handoff.blend_from_rot = foot_handoff.last_rot;
            foot_handoff.blend_from_y = foot_handoff.last_y;
            foot_handoff.blend_started_ms = Some(now_ms);
        }
        if let Some(start_ms) = foot_handoff.blend_started_ms {
            let t = ((now_ms - start_ms) / FOOT_HANDOFF_MS).clamp(0.0, 1.0) as f32;
            if t < 1.0 {
                let s = t * t * (3.0 - 2.0 * t);
                let mut tweaked = false;
                for (k, bone) in LEG_BONES.iter().enumerate() {
                    if let (Some(from_q), Some(node)) = (
                        foot_handoff.blend_from_rot[k],
                        character.profile.node(*bone),
                    ) {
                        locals[node].rotation = from_q.slerp(locals[node].rotation, s);
                        tweaked = true;
                    }
                }
                if let Some(from_y) = foot_handoff.blend_from_y {
                    let blended_y = from_y + (placed.0[13] - from_y) * s;
                    base[1] += blended_y - placed.0[13];
                    placed.0[13] = blended_y;
                }
                if tweaked {
                    rig.world_matrices(locals, worlds);
                }
            } else {
                foot_handoff.blend_started_ms = None;
            }
        }
        foot_handoff.used_stride = used_stride;
        foot_handoff.last_y = Some(placed.0[13]);
        for (k, bone) in LEG_BONES.iter().enumerate() {
            foot_handoff.last_rot[k] = character
                .profile
                .node(*bone)
                .map(|node| locals[node].rotation);
        }
    } else {
        foot_handoff = FootHandoff::default();
    }
    FootingResult {
        base,
        placed,
        stride,
        planted,
        attack_feet,
        foot_handoff,
        planned_arc,
    }
}

pub(super) struct FallOutcome {
    pub(super) base: [f32; 3],
    pub(super) placed: Mat4,
    pub(super) physical_active: bool,
    pub(super) zero_hp: bool,
}

#[allow(
    clippy::too_many_arguments,
    reason = "steps ragdoll fall physics and emits ground contacts"
)]
pub(super) fn apply_falls_and_contacts(
    character: &Character,
    name: &str,
    figure: &ModelInput<'_>,
    grid: &GridView,
    pose: &StandardPose,
    mut base: [f32; 3],
    mut placed: Mat4,
    ground: Vec3,
    height_m: f32,
    is_acting: bool,
    rolling: bool,
    now_ms: f64,
    motions: Option<&MotionLibrary>,
    ik_backend: &IkBackend,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
    old_drawn: &mut BTreeMap<String, Drawn>,
    contacts: &mut Vec<[f32; 4]>,
    body_impacts: &mut Vec<(&'static str, [f32; 3])>,
    review: (&mut Review, u64),
) -> FallOutcome {
    let rig = &character.model.rig;
    let floor = Floor {
        grid,
        fallback: figure.base[1],
    };
    let zero_hp = figure.vitals.0 <= 0;
    let frame = crate::battle_fall::Frame {
        rig,
        profile: &character.profile,
        floor: Floor {
            grid,
            fallback: figure.base[1],
        },
        condition: figure.pose,
        zero_hp,
        base: ground,
        now_ms,
        urgent: is_acting || figure.moving.is_some(),
        motions,
    };
    let physical = old_drawn
        .get_mut(figure.id)
        .filter(|state| state.character == name)
        .and_then(|state| state.falls.update(&frame, pose, placed));
    if let Some(physical) = &physical {
        character.profile.pose_locals(rig, &physical.pose, locals);
        rig.world_matrices(locals, worlds);
        base = ground.to_array();
        placed = physical.placed;
        frame.ground_body(&mut placed, worlds, height_m, contacts);
        if let Some(state) = old_drawn.get_mut(figure.id)
            && let Some(pt) = state.falls.check_body_impact(
                &character.profile,
                worlds,
                placed,
                &frame.floor,
                height_m,
            )
        {
            let cause = if figure.pose == Pose::Dead {
                "died"
            } else {
                "down"
            };
            body_impacts.push((cause, pt));
        }
        if figure.pose == Pose::Dead
            && let Some(state) = old_drawn.get_mut(figure.id)
            && let Some([left, right]) = state.falls.fit_fallen_boots(
                &frame.floor,
                ik_backend.solver(),
                &mut IkPose {
                    rig,
                    profile: &character.profile,
                    locals,
                    worlds,
                    placed,
                },
                &character.footing,
                height_m,
                contacts,
            )
            && review.0.enabled
        {
            review.0.note(
                review.1,
                "fall_pose",
                format!(
                    "actor:{}/stage:{now_ms:.1}/height:{height_m:.3}/\
                         left:{left:.4}/right:{right:.4}",
                    figure.id
                ),
            );
        }
    }
    if rolling && physical.is_none() {
        frame.ground_body(&mut placed, worlds, height_m, contacts);
    }
    if !rolling && physical.is_none() && figure.pose == Pose::Standing && figure.look.fade > 0. {
        for (ankle, toes) in [
            (StandardBone::LeftFoot, StandardBone::LeftToes),
            (StandardBone::RightFoot, StandardBone::RightToes),
        ] {
            let joint = |bone| {
                worlds
                    .get(character.profile.node(bone)?)
                    .map(|world| placed.transform_point(world.translation()))
            };
            if let Some(foot) = joint(ankle) {
                let sole = (foot + joint(toes).unwrap_or(foot)) * 0.5;
                let support_y = floor
                    .height(sole.x, sole.z)
                    .clamp(ground.y - 0.11, ground.y + 0.09);
                let lift = ((sole.y - support_y) / height_m.max(0.1) - 0.06).max(0.);
                let radius = height_m * (0.18 - lift).max(0.);
                if radius > 0.025 {
                    contacts.push([sole.x, support_y, sole.z, radius]);
                }
            }
        }
    }
    FallOutcome {
        base,
        placed,
        physical_active: physical.is_some(),
        zero_hp,
    }
}
