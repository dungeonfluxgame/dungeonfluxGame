//! Aim target calculation, bow draw IK, and analytic two-handed off-hand grip IK for
//! [`super::super::ModelStage`].

use std::collections::BTreeMap;

use df_rig::{
    ArmSide, IkBackend, IkPose, Mat4, Quat, SocketFrame, Transform, TwoBoneIkConfig, Vec3,
    WeaponClass, WeaponSocket,
};

use crate::animator::{BodyAnchors, Punch, body_anchors};
use crate::figures::Pose;
use crate::models::{AnimState, ClipEntry};
use crate::weapon_hold::PosedRig;
use crate::weapons::{
    GuardMotion, WeaponManifest, WeaponPlacement, WeaponUseMode, WielderBody, offhand_grip,
    stands_on_guard, two_hand_hold, weapon_hand_pull,
};

use super::super::{Character, Drawn, ModelInput};

pub(super) struct AimTargets {
    pub(super) bow_blend_and_draw: (f32, bool),
    pub(super) bow_ready: bool,
    pub(super) point_ready: bool,
    pub(super) aim: Option<Vec3>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "computes bow timing and strike aim target"
)]
pub(super) fn compute_aim_targets(
    figure: &ModelInput<'_>,
    base: [f32; 3],
    height_m: f32,
    class: Option<WeaponClass>,
    anim_state: AnimState,
    is_acting: bool,
    waiting_draw: Option<(u64, f32, bool)>,
    clip_time_s: Option<f32>,
    playing_clip: Option<&ClipEntry>,
    step_target: Option<[f32; 3]>,
    thrust: f32,
    missed: bool,
) -> AimTargets {
    let bow_blend_and_draw = waiting_draw.map_or_else(
        || bow_timing(anim_state, is_acting, clip_time_s, playing_clip),
        |(_, blend, drawing)| (blend, drawing),
    );
    let bow_ready = class == Some(WeaponClass::Bow)
        && matches!(anim_state, AnimState::Idle | AnimState::Ranged);
    let point_ready = class == Some(WeaponClass::Thrown)
        && matches!(
            anim_state,
            AnimState::Idle | AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
        );
    let aim = step_target.map(|point| {
        let mut at = Vec3::from_array(point);
        if thrust > 0. && class == Some(WeaponClass::Polearm) {
            // An oversized defender's chest can sit above the
            // attacker's head. Meet the torso on its lower ribs.
            let excess = (figure.target_height.unwrap_or(height_m) - height_m).max(0.);
            at.y -= (excess * 0.27).min(height_m * 0.32) * thrust;
            if !missed && excess > 0.4 * height_m {
                // Keep the planted step on its original line, but
                // meet the near ribs instead of burying the blade
                // in the centre of the larger rig.
                let chest = figure.aim_target.map(Vec3::from_array).unwrap_or(at);
                let toward = Vec3::new(chest.x - base[0], 0., chest.z - base[2]);
                if let Some(dir) = toward.normalized() {
                    let near = (height_m + excess) * 0.09;
                    let point = Vec3::new(chest.x, at.y.min(base[1] + height_m * 1.005), chest.z)
                        - dir * near;
                    at = at.lerp(point, thrust);
                }
            }
        }
        if thrust > 0. && class == Some(WeaponClass::Dagger) {
            // The anchor is the centre of the defender. Stop at the
            // near face of the torso so the short grip stays visible.
            let ray = Vec3::new(at.x - base[0], 0., at.z - base[2]);
            if let Some(dir) = ray.normalized() {
                at = at - dir * (figure.target_height.unwrap_or(height_m) * 0.077).min(0.21);
            }
        }
        if missed && thrust > 0. {
            // Direct a failed performance past the silhouette, not through it.
            let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
            at = at - across * (0.51 * thrust) + Vec3::UP * (0.36 * thrust);
        }
        at
    });
    AimTargets {
        bow_blend_and_draw,
        bow_ready,
        point_ready,
        aim,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "solves arm IK for bow draw, punches, thrusts, and thrown aim"
)]
pub(super) fn solve_aim_and_bow_ik(
    character: &Character,
    figure: &ModelInput<'_>,
    placed: Mat4,
    figure_rot: Quat,
    height_m: f32,
    class: Option<WeaponClass>,
    by_hold: bool,
    physical_active: bool,
    targets: &AimTargets,
    punch: Option<Punch>,
    striking: bool,
    thrust: f32,
    waiting_draw_none: bool,
    clip_time_s: Option<f32>,
    playing_clip: Option<&ClipEntry>,
    ik_backend: &IkBackend,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
) {
    let rig = &character.model.rig;
    if targets.bow_ready
        && by_hold
        && targets.bow_blend_and_draw.0 > 0.
        && !physical_active
        && figure.pose == Pose::Standing
        && let Some(target) = targets.aim
    {
        let mut posed = PosedRig {
            rig,
            profile: &character.profile,
            locals,
            worlds,
            placed: &placed,
        };
        posed.present_draw(ArmSide::Left, target, targets.bow_blend_and_draw.0);
    }
    // The short authored loose starts only 233 ms before release.
    // Raise the arms on the full action clock before fitting the
    // measured hand to the grip, including on engine-driven rigs.
    if (!by_hold
        || punch.is_some()
        || (targets.bow_ready && targets.bow_blend_and_draw.0 > 0.)
        || (thrust > 0. && matches!(class, Some(WeaponClass::OneHandedHafted))))
        && !physical_active
        && figure.pose == Pose::Standing
        && let Some(at) = targets.aim
        && let Some(anchors) = body_anchors(&character.profile, worlds, &placed)
        && (targets.point_ready || targets.bow_ready || thrust > 0.)
    {
        // Correct the imported performance on this actor's own proportions and
        // the live target height, before skinning, attachments and cloth.
        let sockets = character.profile.socket_frames(worlds, &placed, figure_rot);
        let mut solve = |socket: WeaponSocket, side, goal, weight| {
            if let Some(hand) = sockets[socket.index()] {
                ik_backend.solver().solve_arm(
                    &mut IkPose {
                        rig,
                        profile: &character.profile,
                        locals,
                        worlds,
                        placed,
                    },
                    hand.origin.lerp(goal, weight),
                    TwoBoneIkConfig {
                        side,
                        deadzone_m: 0.,
                        full_blend_m: 0.,
                        // Leave a visible elbow bend at maximum reach,
                        // including on short arms and during release.
                        max_reach_share: if targets.bow_ready { 0.966 } else { 0.975 },
                    },
                );
            }
        };
        let chest = Vec3::from_array(anchors.chest);
        let across = Vec3::new(figure.heading.cos(), 0., -figure.heading.sin());
        // Keep both hands in a relaxed low guard between actions. The source
        // clips have wildly different arm rolls and high guards on some rigs.
        let forward = Vec3::new(figure.heading.sin(), 0., figure.heading.cos());
        let low = chest + (forward * 0.13 - Vec3::UP * 0.19) * height_m;
        let right = low - across * (height_m * 0.13);
        let left = low + across * (height_m * 0.13);
        if let Some(take) = punch {
            let socket = if take.side == ArmSide::Left {
                WeaponSocket::LeftHand
            } else {
                WeaponSocket::RightHand
            };
            solve(socket, take.side, take.goal(chest, at, height_m), thrust);
        } else if striking && !targets.point_ready {
            // Blend a short reach over the Lua take at contact. Retain the
            // authored wind-up and recovery, and let the grip solver own
            // the support hand on two-handed moves.
            let axis = (at - chest).normalized().unwrap_or(forward);
            let reach = if class == Some(WeaponClass::TwoHandedBlade) {
                0.18
            } else {
                0.28
            };
            solve(
                WeaponSocket::RightHand,
                ArmSide::Right,
                chest + (axis * reach - across * 0.055) * height_m,
                thrust * 0.86,
            );
        } else if targets.point_ready {
            let axis = (at - chest).normalized().unwrap_or(forward);
            let hand = chest + (axis * 0.235 - across * 0.115) * height_m;
            solve(
                WeaponSocket::RightHand,
                ArmSide::Right,
                right.lerp(hand, thrust),
                0.9 + 0.1 * thrust,
            );
            solve(
                WeaponSocket::LeftHand,
                ArmSide::Left,
                left,
                0.8 * (1. - thrust),
            );
        } else {
            // Maintain separation from the stowed blade and the torso
            // even before or just after the actual shot.
            let left = left + (across * 0.065 + forward * 0.04 - Vec3::UP * 0.022) * height_m;
            let weight = targets.bow_blend_and_draw.0;
            let draw = Vec3::from_array(anchors.head)
                + (forward * 0.005 - across * 0.074 - Vec3::UP * 0.014) * height_m;
            let axis = (at - draw).normalized().unwrap_or(Vec3::UP);
            let bow = draw + axis * (height_m * 0.398);
            let release = clip_time_s
                .filter(|_| waiting_draw_none)
                .zip(playing_clip)
                .and_then(|(t, clip)| Some((t - clip.release_s?) / clip.speed))
                .unwrap_or(-1.);
            // Let the string hand come back alongside the cheek on
            // release instead of freezing under the chin.
            let follow = ease_in((release + 0.012) / 0.085);
            let pull = bow.lerp(draw, 0.46 + 0.54 * weight)
                - (forward * 0.087 + across * 0.065 - Vec3::UP * 0.027) * (height_m * follow);
            solve(
                WeaponSocket::LeftHand,
                ArmSide::Left,
                if by_hold { bow } else { left.lerp(bow, weight) },
                if by_hold {
                    weight
                } else {
                    0.91 + 0.09 * weight
                },
            );
            solve(
                WeaponSocket::RightHand,
                ArmSide::Right,
                if by_hold {
                    pull
                } else {
                    right.lerp(pull, weight)
                },
                if by_hold {
                    weight
                } else {
                    0.91 + 0.09 * weight
                },
            );
        }
    }
}

pub(super) struct TwoHandedOutcome {
    pub(super) body: Option<BodyAnchors>,
    pub(super) forward: Vec3,
    pub(super) wielder: Option<WielderBody>,
    pub(super) guard: GuardMotion,
    pub(super) two_handed_hold: Option<SocketFrame>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "computes wielder body capsules and analytic two-handed off-hand IK"
)]
pub(super) fn solve_two_handed_grip(
    character: &Character,
    name: &str,
    figure: &ModelInput<'_>,
    placed: Mat4,
    figure_rot: Quat,
    base: [f32; 3],
    ground: Vec3,
    heading: f32,
    height_m: f32,
    anim_state: AnimState,
    by_hold: bool,
    physical_active: bool,
    thrust: f32,
    aim: Option<Vec3>,
    now_ms: f64,
    placements: Option<&[WeaponPlacement]>,
    weapon_manifest: Option<&WeaponManifest>,
    ik_backend: &IkBackend,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
    old_drawn: &mut BTreeMap<String, Drawn>,
) -> TwoHandedOutcome {
    let rig = &character.model.rig;
    // The wielder's head, torso and pelvis, which no weapon passes through (an arm's IK
    // leaves them where they are).
    let before_ik = character.profile.socket_frames(worlds, &placed, figure_rot);
    let body = body_anchors(&character.profile, worlds, &placed);
    let forward = Vec3::new(heading.sin(), 0.0, heading.cos());
    let wielder = body.as_ref().filter(|_| !physical_active).and_then(|body| {
        WielderBody::new(
            body,
            &before_ik,
            height_m,
            forward,
            stands_on_guard(anim_state).then(|| Vec3::from_array(base)),
        )
    });
    // Zero-iteration analytic 2-bone left-arm IK onto a two-handed weapon's off-hand
    // grip (`weapons::two_hand_hold`, never behind the chest or out of reach), run
    // BEFORE `skin.joint_matrices`; when the off hand can take no grip from where the
    // clip holds the weapon, the right arm first brings it in toward the guard
    // (`weapons::weapon_hand_pull`). The weapon is then drawn as that hold.
    let mut guard = GuardMotion::default();
    let mut two_handed_hold = None;
    if !by_hold
        && let (Some(placements), Some(manifest)) = (placements, weapon_manifest)
        && let Some(primary) = placements
            .iter()
            .find(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
        && let Some(mut resolved) = manifest.resolve(&primary.weapon_id)
        && let Some(mut right) = before_ik[WeaponSocket::RightHand.index()]
        && let Some(left) = before_ik[WeaponSocket::LeftHand.index()]
        && let Some(wielder) = &wielder
    {
        character
            .hands
            .fit_mesh(&mut resolved, height_m, primary.slot, primary.socket);
        let meta = &resolved.meta;
        let scale = resolved.drawn_scale(height_m);
        let mut hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
        if hold.is_none()
            && let Some(pull) = weapon_hand_pull(right, left, meta, scale, resolved.girth, wielder)
        {
            let _ = ik_backend.solver().solve_arm(
                &mut IkPose {
                    rig,
                    profile: &character.profile,
                    locals,
                    worlds,
                    placed,
                },
                pull,
                TwoBoneIkConfig {
                    side: ArmSide::Right,
                    deadzone_m: 0.0,
                    full_blend_m: 0.0,
                    ..TwoBoneIkConfig::default()
                },
            );
            if let Some(moved) =
                character
                    .profile
                    .socket_frame(WeaponSocket::RightHand, worlds, &placed, figure_rot)
            {
                right = moved;
                hold = two_hand_hold(right, left, meta, scale, resolved.girth, wielder);
            }
        }
        if let (Some(mut hold), Some(secondary)) = (hold, meta.secondary_grip_m) {
            if thrust > 0.
                && !meta.clamp_offhand_ik
                && let Some(to) = aim.and_then(|at| (at - hold.origin).normalized())
            {
                let arc = Quat::from_to(hold.rotation.rotate(Vec3::UP), to);
                let aimed = SocketFrame {
                    rotation: hold.rotation.slerp(arc * hold.rotation, thrust),
                    ..hold
                };
                let aimed =
                    crate::weapons::settle_in_hand(aimed, meta, scale, resolved.girth, wielder);
                if wielder.holds(offhand_grip(aimed, secondary, scale)) {
                    hold = aimed;
                }
            }
            if anim_state == AnimState::Idle && !meta.clamp_offhand_ik {
                if let Some(previous) = old_drawn.get_mut(figure.id)
                    && previous.character == name
                    && previous
                        .carried
                        .as_ref()
                        .is_some_and(|items| items.contains(primary))
                {
                    guard = std::mem::take(&mut previous.guard);
                }
                hold = guard.smooth(hold, meta, scale, resolved.girth, wielder, now_ms);
            }
            if figure.duck > 0. && !meta.clamp_offhand_ik {
                // Fold a long prop across the knees instead of driving
                // its end down through the ground during the crouch.
                let tip = crate::weapons::drawn_tip(meta, resolved.girth);
                let vector = hold.rotation.rotate(tip) * scale;
                let floor = ground.y + 0.06 - hold.origin.y;
                if vector.y < floor {
                    let mut level = Vec3::new(vector.x, 0., vector.z);
                    let y = (floor / vector.length().max(0.01)).clamp(-1., 1.);
                    level =
                        level.normalized().unwrap_or(forward) * (1. - y * y).sqrt() + Vec3::UP * y;
                    let lifted = SocketFrame {
                        rotation: Quat::from_to(vector, level) * hold.rotation,
                        ..hold
                    };
                    let lifted =
                        crate::weapons::clear_of_body(lifted, meta, scale, &wielder.capsules);
                    if wielder.holds(offhand_grip(lifted, secondary, scale)) {
                        hold = lifted;
                    }
                }
            }
            let _ = ik_backend.solver().solve_arm(
                &mut IkPose {
                    rig,
                    profile: &character.profile,
                    locals,
                    worlds,
                    placed,
                },
                offhand_grip(hold, secondary, scale),
                TwoBoneIkConfig {
                    deadzone_m: 0.0,
                    full_blend_m: 0.0,
                    ..TwoBoneIkConfig::default()
                },
            );
            two_handed_hold = Some(hold);
        }
    }
    TwoHandedOutcome {
        body,
        forward,
        wielder,
        guard,
        two_handed_hold,
    }
}

fn ease_in(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn bow_timing(
    anim_state: AnimState,
    is_acting: bool,
    clip_time_s: Option<f32>,
    playing_clip: Option<&ClipEntry>,
) -> (f32, bool) {
    if anim_state != AnimState::Ranged || !is_acting {
        return (0.0, false);
    }
    let (Some(t), Some(clip)) = (clip_time_s, playing_clip) else {
        return (0.5, false);
    };
    let from_s = clip.from_s.unwrap_or(0.0);
    let release = clip.release_s.unwrap_or(from_s + 0.8);
    let draw_start = from_s + 0.10 * (release - from_s);
    let is_drawing = t >= draw_start && t < release;
    let blend = ease_in((t - from_s) / (0.68 * (release - from_s)).max(0.05))
        * (1. - ease_in((t - release - 0.14) / 0.56));
    (blend, is_drawing)
}
