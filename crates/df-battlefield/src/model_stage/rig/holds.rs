//! Machine-driven weapon holds, strike contact staging, open guard, bow sighting, and
//! post-hold elbow guard corrections for [`super::super::ModelStage`].

use std::collections::BTreeMap;

use df_rig::{
    ArmSide, ElbowGuard, IkPose, Mat4, Quat, Transform, Vec3, WeaponClass, WeaponSocket,
};

use crate::animator::Animator;
use crate::battle_fall::Floor;
use crate::figures::Pose;
use crate::models::AnimState;
use crate::review::Review;
use crate::weapon_hold::{FigureHolds, HeldPose, HoldRequest, PosedRig, curve_nocks};
use crate::weapons::{WeaponManifest, WeaponPlacement, WeaponUseMode};

use super::arm_ik::AimTargets;
use super::super::{Character, Drawn, ModelInput, WeaponSlot};

pub(super) struct HoldOutcome {
    pub(super) held: Vec<HeldPose>,
    pub(super) contact_pivot: Option<(ArmSide, Vec3)>,
    pub(super) grip_class: Option<WeaponClass>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "stages measured weapon holds, contacts, guards, and bow sighting"
)]
pub(super) fn solve_weapon_holds(
    character: &Character,
    figure: &ModelInput<'_>,
    animator: &Animator,
    placed: Mat4,
    base: [f32; 3],
    heading: f32,
    height_m: f32,
    class: Option<WeaponClass>,
    anim_state: AnimState,
    by_hold: bool,
    physical_active: bool,
    advancing: bool,
    striking: bool,
    missed: bool,
    delta: f32,
    thrust: f32,
    targets: &AimTargets,
    now_ms: f64,
    placements: Option<&[WeaponPlacement]>,
    weapon_manifest: Option<&WeaponManifest>,
    weapons: &BTreeMap<String, WeaponSlot>,
    holds_map: &mut BTreeMap<String, FigureHolds>,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
) -> HoldOutcome {
    let rig = &character.model.rig;
    // The machine's pose and the planted feet stand; now the hold: each weapon in its
    // measured hand, pointed, the off hand on a two-handed one, a shield faced out.
    let mut held = Vec::new();
    let mut contact_pivot = None;
    let mut grip_class = None;
    if by_hold && let (Some(placements), Some(manifest)) = (placements, weapon_manifest) {
        let in_hand: Vec<_> = placements
            .iter()
            .filter(|placement| {
                // During spell casting, let the authored cast clip drive one-handed
                // arms directly so WeaponHold::aim never twists a sickle/wand elbow
                // above the shoulder.
                if matches!(anim_state, AnimState::Cast)
                    && placement.mode == WeaponUseMode::OneHanded
                {
                    return false;
                }
                matches!(
                    placement.mode,
                    WeaponUseMode::OneHanded
                        | WeaponUseMode::TwoHanded
                        | WeaponUseMode::Bow
                        | WeaponUseMode::Shield
                )
            })
            .filter_map(|placement| {
                let mut resolved = manifest.resolve(&placement.weapon_id)?;
                curve_nocks(&mut resolved);
                Some((placement, resolved))
            })
            .collect();
        let mut wanted: Vec<_> = in_hand
            .iter()
            .map(|(placement, resolved)| HoldRequest {
                slot: placement.slot,
                weapon_id: &placement.weapon_id,
                meta: &resolved.meta,
                scale: resolved.drawn_scale(height_m),
                socket: placement.socket,
                both_hands: placement.mode == WeaponUseMode::TwoHanded,
            })
            .collect();
        // The weapon in both hands first: its off hand is the other arm.
        wanted.sort_by_key(|request| !request.both_hands);
        let mut posed = PosedRig {
            rig,
            profile: &character.profile,
            locals,
            worlds,
            placed: &placed,
        };
        let holds = holds_map.entry(figure.id.to_owned()).or_default();
        holds.carry = animator.carry_weights();
        holds.guard = animator.guard_share();
        holds.resting = animator.resting_grip(now_ms)
            && !advancing
            && figure.moving.is_none()
            && figure.crossing.is_none()
            && figure.travel.is_none()
            && thrust <= 0.;
        grip_class = wanted
            .first()
            .map(|r| crate::weapons::grip_class(r.meta.class, r.both_hands));
        held = holds.pose(&character.hands, &wanted, height_m, &mut posed, now_ms);
        if let Some(bind) = figure.crossing
            && !physical_active
            && figure.pose == Pose::Standing
            && let Some(request) = wanted
                .iter()
                .find(|w| w.both_hands && w.meta.class == WeaponClass::Polearm)
        {
            HeldPose::stage_crossing(&mut held, &mut posed, request, bind);
        } else if (thrust > 0.
            || (striking
                && !missed
                && grip_class == Some(WeaponClass::TwoHandedHafted)
                && (0.0..crate::weapon_hold::HAFT_RECOVERY_S).contains(&delta)))
            && !physical_active
            && let Some(target) = targets.aim
            && let Some((primary, _)) = in_hand.iter().find(|(item, _)| item.is_primary_active)
            && let Some(request) = wanted.iter().find(|w| w.slot == primary.slot)
            && matches!(
                primary.mode,
                WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded
            )
        {
            // Continue the arc through the contact beat. The animated
            // hand stays attached through approach and recovery.
            let point = if missed && request.both_hands {
                let across = Vec3::new(heading.cos(), 0., -heading.sin());
                let t = (delta / 0.17).clamp(-1., 1.);
                target + (across * 0.52 - Vec3::UP * 0.70) * t
            } else if !missed
                && !request.both_hands
                && matches!(
                    request.meta.class,
                    WeaponClass::Thrown | WeaponClass::OneHandedBlade | WeaponClass::OneHandedHafted
                )
                && let Some(cut) = animator.cued_move().and_then(|key| {
                    crate::weapon_hold::single_cut(
                        key,
                        target,
                        heading,
                        [height_m, figure.target_height.unwrap_or(height_m)],
                        delta,
                    )
                })
            {
                cut
            } else if primary.weapon_id == "scimitar"
                || class == Some(WeaponClass::OneHandedHafted)
            {
                let side = Vec3::new(heading.cos(), 0., -heading.sin());
                let sweep = (delta / 0.18).clamp(-1., 1.);
                target + (side * 0.60 - Vec3::UP * 0.44) * sweep
            } else {
                target
            };
            if !missed && request.both_hands && grip_class == Some(WeaponClass::TwoHandedHafted) {
                // Keep the reach envelope and authored hand spacing.
                // Only the final contact pass follows the loaded edge.
                let mut meta = request.meta.clone();
                let mut room = None;
                if let Some((_, resolved)) = in_hand.iter().find(|(p, _)| p.slot == request.slot)
                    && let Some(WeaponSlot::Ready(mesh)) = weapons.get(resolved.mesh_id)
                    && let Some(edge) = mesh.haft_edge
                {
                    meta.tip_offset_m = edge;
                    room = mesh.haft_bounds.map(|bounds| (bounds, base[1]));
                }
                HeldPose::stage_hafted_hit(
                    &mut held,
                    &mut posed,
                    &HoldRequest {
                        meta: &meta,
                        ..*request
                    },
                    target,
                    figure.target_height.unwrap_or(height_m),
                    delta,
                    room,
                );
            } else {
                HeldPose::stage_contact(
                    &mut held,
                    &mut posed,
                    request,
                    point,
                    if matches!(class, Some(WeaponClass::Polearm | WeaponClass::Dagger)) {
                        thrust
                    } else {
                        thrust * thrust
                    },
                );
            }
            if request.meta.class == WeaponClass::Dagger
                && let Some(prop) = held.iter().find(|p| p.slot == request.slot)
            {
                contact_pivot = prop.contact_pivot(&posed, request, thrust);
            }
        }
        if !striking
            && figure.pose == Pose::Standing
            && !physical_active
            && let Some((from, age)) = figure.incoming_blow
            && let Some((primary, _)) = in_hand.iter().find(|(p, _)| {
                p.is_primary_active
                    && matches!(p.mode, WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded)
            })
            && let Some(request) = wanted.iter().find(|r| r.slot == primary.slot)
            && let Some(prop) = held.iter_mut().find(|p| p.slot == primary.slot)
        {
            prop.open_guard(
                &mut posed,
                request,
                Vec3::from_array(from) - Vec3::from_array(base),
                age,
                base[1],
            );
        }
        if targets.bow_ready
            && targets.bow_blend_and_draw.0 > 0.
            && let Some(target) = targets.aim
            && let Some(bow) = wanted
                .iter()
                .find(|w| w.meta.class == WeaponClass::Bow)
            && let Some(grip) = held.iter_mut().find(|p| p.slot == bow.slot)
        {
            grip.sight_bow(
                &mut posed,
                bow,
                &character.hands,
                target,
                targets.bow_blend_and_draw.0,
            );
        }
    } else {
        holds_map.remove(figure.id);
    }
    HoldOutcome {
        held,
        contact_pivot,
        grip_class,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "runs post-hold elbow guard, review capture, and grip re-anchoring"
)]
pub(super) fn apply_elbow_guard(
    character: &Character,
    name: &str,
    figure: &ModelInput<'_>,
    placed: Mat4,
    figure_rot: Quat,
    physical_active: bool,
    is_acting: bool,
    advancing: bool,
    planned_arc: Option<[f32; 2]>,
    floor: &Floor<'_>,
    now_ms: f64,
    placements: Option<&[WeaponPlacement]>,
    grip_class: Option<WeaponClass>,
    contact_pivot: Option<(ArmSide, Vec3)>,
    held: &mut [HeldPose],
    old_drawn: &BTreeMap<String, Drawn>,
    locals: &mut Vec<Transform>,
    worlds: &mut Vec<Mat4>,
    review: (&mut Review, u64),
) -> ElbowGuard {
    let rig = &character.model.rig;
    let mut elbows = ElbowGuard::default();
    if !physical_active && figure.pose == Pose::Standing {
        if let Some(last) = old_drawn.get(figure.id).filter(|p| p.character == name) {
            elbows = last.elbows;
        }
        let old_sockets = character.profile.socket_frames(worlds, &placed, figure_rot);
        if matches!(
            grip_class,
            Some(
                WeaponClass::Dagger
                    | WeaponClass::OneHandedBlade
                    | WeaponClass::OneHandedHafted
                    | WeaponClass::Wand
            )
        ) {
            let gripping = HeldPose::gripping(held);
            for (i, (side, socket)) in [
                (ArmSide::Right, WeaponSocket::RightHand),
                (ArmSide::Left, WeaponSocket::LeftHand),
            ]
            .into_iter()
            .enumerate()
            {
                if gripping[i]
                    && let Some(hand) = old_sockets[socket.index()]
                {
                    let pivot = contact_pivot
                        .filter(|(s, _)| *s == side)
                        .map_or(hand.origin, |(_, tip)| tip);
                    crate::weapon_hold::guide_short_arm(
                        &mut PosedRig {
                            rig,
                            profile: &character.profile,
                            locals,
                            worlds,
                            placed: &placed,
                        },
                        side,
                        pivot,
                    );
                }
            }
        }
        let mut ik = IkPose {
            rig,
            profile: &character.profile,
            locals,
            worlds,
            placed,
        };
        let haft = held.iter().find_map(|prop| {
            Some((
                prop.haft_pivots?,
                prop.haft_palms(ik.profile, ik.worlds, &ik.placed)?[0],
            ))
        });
        if let Some((side, tip)) = contact_pivot {
            elbows.apply_at_contact(&mut ik, now_ms, side, tip);
        } else if let Some((pivots, _)) = haft {
            elbows.apply_measured_grips(&mut ik, now_ms, pivots);
        } else {
            elbows.apply_weapon_grips(&mut ik, now_ms, HeldPose::gripping(held), grip_class);
        }
        elbows.settle_free_wrist(&mut ik, now_ms, HeldPose::free_hand(held));
        // Measure after the last hinge correction. Track only
        // the moving or acting rigs so a crowd of idle guards
        // cannot drown out the actual contact frames.
        if review.0.enabled && (figure.travel.is_some() || is_acting || advancing) {
            let seq = figure
                .contact
                .filter(|_| figure.attack_hit.is_some() && figure.travel.is_none())
                .map_or(review.1, |(seq, _)| seq);
            review.0.rig_pose(
                seq,
                figure.id,
                now_ms,
                &ik,
                crate::review::RigContact {
                    feet: &character.footing,
                    floor,
                    arc: planned_arc,
                    support: held.iter().find_map(|p| p.off_hand),
                },
            );
        }
        // Keep a strap attached to the corrected forearm. A hard
        // flexion stop can also move a hand just outside the grip.
        for prop in held.iter_mut() {
            let Some(item) = placements.and_then(|p| p.iter().find(|p| p.slot == prop.slot)) else {
                continue;
            };
            if let Some((_, old)) = haft
                && let Some([main, support]) =
                    prop.haft_palms(&character.profile, worlds, &placed)
            {
                prop.frame.origin = prop.frame.origin + (main - old);
                if review.0.enabled && is_acting {
                    let local = |point| {
                        prop.frame
                            .rotation
                            .inverse()
                            .rotate(point - prop.frame.origin)
                    };
                    let (a, b) = (local(main), local(support));
                    let seq = figure.contact.map_or(review.1, |(seq, _)| seq);
                    review.0.note(
                        seq,
                        "grip_pose",
                        format!(
                            "actor:{}/stage:{now_ms:.1}/main_mm:{:.2}/support_mm:{:.2}/\
                                 spacing_mm:{:.2}",
                            figure.id,
                            a.x.hypot(a.z) * 1000.,
                            b.x.hypot(b.z) * 1000.,
                            (b.y - a.y).abs() * 1000.
                        ),
                    );
                }
                continue;
            }
            if let Some(old) = old_sockets[item.socket.index()]
                && let Some(new) =
                    character
                        .profile
                        .socket_frame(item.socket, worlds, &placed, figure_rot)
            {
                // The two palm pivots already define the shaft.
                // Copying the main hand roll onto it a second time
                // would sweep the other end out of the support hand.
                if prop.off_hand.is_some() {
                    prop.frame.origin = prop.frame.origin + (new.origin - old.origin);
                    continue;
                }
                let turn = new.rotation * old.rotation.inverse();
                prop.frame.origin = new.origin + turn.rotate(prop.frame.origin - old.origin);
                prop.frame.rotation = (turn * prop.frame.rotation).normalized();
            }
        }
    }
    elbows
}
