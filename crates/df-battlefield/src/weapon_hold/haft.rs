use df_rig::{ArmSide, Quat, StandardBone, Vec3, WeaponClass, WeaponSocket};

use super::{HeldPose, HoldRequest, PosedRig, forearm_bone, hand_bone, other};

#[derive(Clone, Copy)]
pub(super) struct Swing {
    goal: Quat,
    blend: f32,
    clear: f32,
    lock_contact: f32,
}

// Keep the clearance pass through the low hold after a charge.
pub(crate) const HAFT_RECOVERY_S: f32 = 0.78;

/// Axial and radial limits of the actual mesh before character scaling.
#[derive(Clone, Copy)]
pub(crate) struct HaftBounds {
    rear: f32,
    front: f32,
    radial: f32,
}

impl HaftBounds {
    pub(crate) fn measure(positions: &[[f32; 3]]) -> Self {
        let mut bounds = Self {
            rear: 0.,
            front: 0.,
            radial: 0.,
        };
        for &[x, y, z] in positions {
            bounds.rear = bounds.rear.min(y);
            bounds.front = bounds.front.max(y);
            bounds.radial = bounds.radial.max(x * x + z * z);
        }
        bounds.radial = bounds.radial.sqrt();
        bounds
    }
}

impl HeldPose {
    /// Meet the near surface on the action clock. Continue down past
    /// contact instead of parking the tip on the defender during recoil.
    /// This pass is only for a confirmed two-hand cut. A miss keeps
    /// the authored clearance and a parry keeps its own crossing point.
    pub(crate) fn stage_hafted_hit(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        chest: Vec3,
        defender_height: f32,
        delta: f32,
        room: Option<(HaftBounds, f32)>,
    ) {
        let ease = |phase: f32| {
            let t = phase.clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        // Keep both palms on a single descending arc until the head
        // has cleared the defender. Returning to a chest target during
        // this interval reverses the cut in the middle of the recoil.
        let release = ease((delta - 0.056) / 0.155);
        let weight = if delta < 0. {
            crate::animator::contact_share(delta)
        } else {
            1. - release
        };
        if weight <= 0. && !(0.0..HAFT_RECOVERY_S).contains(&delta) {
            return;
        }
        let Some(grip) = held.iter_mut().find(|h| h.slot == request.slot) else {
            return;
        };
        let offset = chest - posed.placed.translation();
        let near = Vec3::new(offset.x, 0., offset.z)
            .normalized()
            .unwrap_or(Vec3::ZERO);
        let sweep = (delta / 0.16).clamp(-1., 1.);
        // Approach on the outside shoulder. A vertical line directly
        // above the marked ribs cuts through the face before the cue.
        let side = Vec3::new(-near.z, 0., near.x);
        let outside = ease(-delta / 0.115) * defender_height;
        // A steep diagonal (5:12) exposes the cutting face in profile.
        let travel = (side * -5. - Vec3::UP * 12.) * (1. / 13.);
        let radius = request.meta.length_m * request.scale;
        // Draw back from the contact plane and across the body before
        // yielding the hands to the clip. Scale travel to actual reach.
        let draw = ease(delta / 0.230);
        let retreat = defender_height * 0.08 + outside * 0.135 + radius * 0.28 * draw;
        let target = chest - near * retreat
            + travel * (radius * 0.38 * sweep)
            - side * (radius * 0.085 * draw)
            // Stay high while the support hand travels past the shoulder.
            // Use the prop length so a short rig keeps the same arc.
            + Vec3::UP * (radius * 0.19 * ease(-delta / 0.135));
        // Pitch around the shoulder line before turning the chest.
        // The chest alone cannot redirect a descending two-handed arc.
        if weight > 0. {
            grip.pitch_to_contact(posed, request, target, weight);
            let torso = weight * (1. - ease(delta / 0.14));
            Self::stage_contact(held, posed, request, target, torso);
            if let Some(grip) = held.iter_mut().find(|h| h.slot == request.slot)
                && grip.off_hand.is_some()
            {
                // A tip target alone leaves a free roll about the grip-to-tip
                // line. Match the off-axis edge to the tangent of the cut before
                // projecting both palms into their reachable volumes. Use the
                // actual drawn edge, including custom mesh orientation.
                let edge = crate::weapons::drawn_tip(request.meta, [grip.girth.unwrap_or(1.); 2]);
                let swing = Vec3::new(edge.x, 0., edge.z).normalized().and_then(|face| {
                    let normal = near.cross(travel).normalized()?;
                    let local = Quat::from_basis(Vec3::UP.cross(face), Vec3::UP, face);
                    let (sin, cos) = (0.48 - 0.61 * sweep).sin_cos();
                    let axis = near * cos - travel * sin;
                    let leading = normal.cross(axis);
                    let goal = Quat::from_basis(normal, axis, leading) * local.inverse();
                    let blend = ease((delta + 0.235) / 0.150) * (1. - release);
                    Some(Swing {
                        goal,
                        blend,
                        clear: ease(delta / 0.105),
                        lock_contact: 1.,
                    })
                });
                grip.lean_into_reach(posed, request, target, weight);
                grip.reach_pair(posed, request, target, weight, 1., swing);
            }
        }
        // Once the torso starts to turn, avoid pulling the support arm
        // through the ribs. Lower only high returns about the common
        // shoulder axis. Leave a naturally descending take untouched.
        if delta > 0.055
            && let Some(grip) = held.iter_mut().find(|h| h.slot == request.slot)
        {
            let local = crate::weapons::drawn_tip(request.meta, [grip.girth.unwrap_or(1.); 2]);
            let tip = grip.frame.origin + grip.frame.rotation.rotate(local) * request.scale;
            let excess = tip.y - target.y;
            if excess > 0. {
                let carry = ease((delta - 0.055) / 0.052) * (1. - ease((delta - 0.209) / 0.211));
                grip.pitch_to_contact(posed, request, tip - Vec3::UP * (excess * 1.25), carry);
            }
        }
        if let Some((bounds, floor)) = room
            && let Some(grip) = held.iter_mut().find(|h| h.slot == request.slot)
            && grip.haft_pivots.is_some()
        {
            grip.clear_haft(
                posed,
                request,
                bounds,
                floor,
                near,
                ease(delta.abs() / 0.033),
            );
        }
    }

    // A handle can pass through the body even with both palms and
    // elbows clear. Rotate its rear around the point of contact, then
    // fit the same rigid offset to both hands together.
    fn clear_haft(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        bounds: HaftBounds,
        floor: f32,
        near: Vec3,
        free: f32,
    ) {
        let joint = |b| {
            Some(
                posed
                    .placed
                    .transform_point(posed.worlds.get(posed.profile.node(b)?)?.translation()),
            )
        };
        let (Some(l), Some(r), Some(hip)) = (
            joint(StandardBone::LeftUpperArm),
            joint(StandardBone::RightUpperArm),
            joint(StandardBone::Hips),
        ) else {
            return;
        };
        let span = (l - r).length();
        if span < 1e-5 || bounds.front <= 0. || request.scale <= 0. {
            return;
        }
        let collar = l.lerp(r, 0.5);
        let side = Vec3::UP.cross(near) * if self.side == ArmSide::Right { 1. } else { -1. };
        let facing = (l - r).cross(collar - hip).normalized().unwrap_or(near);
        let girth = self.girth.unwrap_or(1.);
        let local = crate::weapons::drawn_tip(request.meta, [girth; 2]) * request.scale;
        let mut rot = self.frame.rotation;
        let mut tip = self.frame.origin + rot.rotate(local);
        let rear = bounds.rear * request.scale;
        let front = bounds.front * request.scale;
        let mut changed = false;
        // Tight at contact, then open up through the recovery. Test a
        // capsule along the spine against the full length of the shaft.
        let margin = span * (0.423 + 0.095 * free);
        for _ in 0..9 {
            let along = rot.rotate(Vec3::UP);
            let grip = tip - rot.rotate(local);
            let mut push = Vec3::ZERO;
            let mut low = f32::INFINITY;
            for i in 0..=6 {
                let centre = hip.lerp(collar, i as f32 / 6.);
                let at = grip + along * (centre - grip).dot(along).clamp(rear, front);
                let v = at - centre;
                if v.length() < low {
                    low = v.length();
                    let out = (v
                        + side * (span * 0.5 - v.dot(side)).max(0.)
                        + near * (span * 0.25 - v.dot(near)).max(0.))
                    .normalized()
                    .unwrap_or(side);
                    let dot = v.dot(out);
                    push = out * ((dot * dot + margin.powi(2) - low * low).max(0.).sqrt() - dot);
                }
            }
            if low >= margin - span * 0.01 {
                break;
            }
            let tail = along * rear - rot.rotate(local);
            let Some(a) = tail.normalized() else { return };
            tip = tip + push * (free * 0.82);
            let Some(b) = (tail + push * (1.52 - free * 0.86)).normalized() else {
                return;
            };
            rot = (Quat::from_to(a, b) * rot).normalized();
            changed = true;
        }
        // When the primary arm crosses the sternum, turn the shaft
        // past the far shoulder and give the forearm room to bend.
        if changed && free > 0. {
            let grip = tip - rot.rotate(local);
            let origin = if self.side == ArmSide::Right { r } else { l };
            let centre = hip.lerp(collar, 0.45);
            let across = (grip - centre).dot(side) / span;
            let depth = (grip - origin).dot(facing) / span;
            let correction = (0.76 - depth).clamp(0., 0.75) * (across + 0.34).clamp(0., 1.) * free;
            let turn = Quat::from_axis_angle(side.cross(near), correction * 1.23);
            rot = (turn * rot).normalized();
            tip = grip + (facing * 1.25 - side * 0.98) * (span * correction) + rot.rotate(local);
        }
        let along = rot.rotate(Vec3::UP);
        let grip = tip - rot.rotate(local);
        let low = grip.y + (along.y * front).min(along.y * rear)
            - bounds.radial * girth * request.scale * (1. - along.y * along.y).max(0.).sqrt();
        if low < floor + span * 0.05 {
            let rise = floor + span * 0.05 - low;
            // Lift the lower end, including a low pommel during windup.
            let end = if along.y > 0. { rear } else { front };
            let angle = rise / (end.abs().max(0.001) * (1. - along.y * along.y).max(0.12).sqrt());
            let axis = along.cross(Vec3::UP).normalized().unwrap_or(side) * end.signum();
            rot = (Quat::from_axis_angle(axis, angle.min(0.60)) * rot).normalized();
            tip = grip + rot.rotate(local);
            changed = true;
        }
        if changed {
            self.reach_pair(
                posed,
                request,
                tip,
                1.,
                1.,
                Some(Swing {
                    goal: rot,
                    blend: 1.,
                    clear: free,
                    lock_contact: 1. - free,
                }),
            );
        }
    }

    /// Close a reach deficit from the lower spine before solving the
    /// two palms. Preserve the eye line and the planted legs.
    fn lean_into_reach(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
    ) {
        use StandardBone::*;
        let (Some(joint), Some(neck), Some(palms)) = (
            posed.profile.node(Spine),
            posed.profile.node(Neck),
            self.haft_palms(posed.profile, posed.worlds, posed.placed),
        ) else {
            return;
        };
        let at = |i: usize| posed.placed.transform_point(posed.worlds[i].translation());
        let pivot = at(joint);
        let tip = self.frame.origin
            + self.frame.rotation.rotate(crate::weapons::drawn_tip(
                request.meta,
                [self.girth.unwrap_or(1.); 2],
            )) * request.scale;
        let mut lean = 0_f32;
        let mut lever = Vec3::UP;
        for (side, palm) in [self.side, other(self.side)].into_iter().zip(palms) {
            let (Some(a), Some(b)) = (
                posed.profile.node(if side == ArmSide::Left {
                    LeftUpperArm
                } else {
                    RightUpperArm
                }),
                posed.profile.node(forearm_bone(side)),
            ) else {
                return;
            };
            let span = (at(a) - at(b)).length() + (at(b) - palm).length();
            let rear = (0.48 - request.meta.tip_offset_m[1] / request.meta.length_m).clamp(0., 0.2);
            let deficit =
                (target - at(a)).length() - (tip - palm).length() - span * (0.89 - rear * 1.17);
            let arm = at(a) - pivot;
            let correction = deficit / arm.length().max(0.01);
            if correction > lean {
                lean = correction;
                lever = arm.normalized().unwrap_or(Vec3::UP);
            }
        }
        if lean <= 0. {
            return;
        }
        let ray = target - pivot;
        // Rotate towards the limiting shoulder when a pure pitch would
        // leave the shorter grip outside reach. Ease in the twist so a
        // change of limiting side cannot flip the waist at near-zero load.
        let axis_up = Vec3::UP.lerp(lever, (lean * 1.35).min(0.65));
        let Some(axis) = axis_up.cross(ray).normalized() else {
            return;
        };
        let turn = Quat::from_axis_angle(axis, (lean * 1.55).min(0.59) * weight * weight);
        let world = posed.placed.rotation_quat();
        for (index, q) in [(neck, turn.inverse()), (joint, turn)] {
            let basis = posed
                .rig
                .parent(index)
                .map_or(world, |p| world * posed.worlds[p].rotation_quat());
            let local = &mut posed.locals[index].rotation;
            *local = (basis.inverse() * q * basis * *local).normalized();
        }
        posed.rig.world_matrices(posed.locals, posed.worlds);
        self.frame.origin = pivot + turn.rotate(self.frame.origin - pivot);
        self.frame.rotation = (turn * self.frame.rotation).normalized();
    }

    /// Project the handle into both arms' reachable volumes together.
    pub(super) fn reach_pair(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
        fraction: f32,
        swing: Option<Swing>,
    ) {
        let joint = |bone| {
            Some(
                posed
                    .placed
                    .transform_point(posed.worlds.get(posed.profile.node(bone)?)?.translation()),
            )
        };
        let chain = |side: ArmSide| {
            let shoulder = joint(if side == ArmSide::Left {
                StandardBone::LeftUpperArm
            } else {
                StandardBone::RightUpperArm
            })?;
            let elbow = joint(forearm_bone(side))?;
            let socket = if side == ArmSide::Left {
                WeaponSocket::LeftHand
            } else {
                WeaponSocket::RightHand
            };
            let palm = if let Some(pivots) = self.haft_pivots {
                let hand = posed.worlds.get(posed.profile.node(hand_bone(side))?)?;
                posed.placed.transform_point(
                    hand.transform_point(pivots[usize::from(side == ArmSide::Left)]),
                )
            } else {
                posed
                    .profile
                    .socket_frame(
                        socket,
                        posed.worlds,
                        posed.placed,
                        posed.placed.rotation_quat(),
                    )?
                    .origin
            };
            let length = (elbow - shoulder).length() + (palm - elbow).length();
            Some((side, shoulder, palm, length))
        };
        let (Some(primary), Some(support)) = (chain(self.side), chain(other(self.side))) else {
            return;
        };
        let arms = [primary, support];
        let local = crate::weapons::drawn_tip(request.meta, [self.girth.unwrap_or(1.); 2]);
        let blade = self.frame.rotation.rotate(local) * (request.scale * fraction);
        let old = self.frame.origin;
        let cut = crate::weapons::grip_class(request.meta.class, request.both_hands)
            == WeaponClass::TwoHandedHafted;
        // The cutting edge is off the handle axis. Preserve the swing
        // around the support palm instead of straightening it into a thrust.
        let (spoke, line) = if cut {
            (old + blade - support.2, target - support.2)
        } else {
            (blade, target - primary.1.lerp(support.1, 0.45))
        };
        let (Some(from), Some(to)) = (spoke.normalized(), line.normalized()) else {
            return;
        };
        let mut turn = Quat::IDENTITY.slerp(Quat::from_to(from, to), weight);
        if let Some(Swing { goal, blend, .. }) = swing {
            turn = turn.slerp(goal * self.frame.rotation.inverse(), blend);
        }
        let min_reach = if cut { 0.47 } else { 0.31 };
        // At a close crossing the shoulder-to-contact line can fold
        // one arm too far. Swing about the contact itself until each
        // palm lies inside its elbow's reachable annulus.
        let lock = swing.map_or(1., |s| s.lock_contact);
        if (cut || fraction < 1.) && weight > 0.5 && lock > 0. {
            let share = ((weight - 0.5) * 2.).powi(2) * lock;
            // An offset head gives the two arms different lever lengths.
            // Alternate until both shoulders are in range, including on
            // short attackers reaching for a taller defender.
            for _ in 0..if swing.is_some() { 10 } else { 3 } {
                let mut adjusted = false;
                for (_, shoulder, palm, len) in arms {
                    let arm = shoulder - target;
                    let spoke = turn.rotate(palm - old - blade);
                    let radius = (arm - spoke).length();
                    let fitted = radius.clamp(len * min_reach, len * 0.95);
                    if (radius - fitted).abs() < 0.001 {
                        continue;
                    }
                    let Some(axis) = spoke.cross(arm).normalized() else {
                        continue;
                    };
                    let (a, b) = (arm.length(), spoke.length());
                    let angle = |v: f32| (v / (2. * a * b)).clamp(-1., 1.).acos();
                    let current = angle(2. * arm.dot(spoke));
                    let goal = angle(a * a + b * b - fitted * fitted);
                    let tilt = (current - goal).clamp(-0.25, 0.25) * share;
                    turn = (Quat::from_axis_angle(axis, tilt) * turn).normalized();
                    adjusted = true;
                }
                if !adjusted {
                    break;
                }
            }
        }
        let mut grip = if let Some(Swing { blend, .. }) = swing {
            let carry = (old + blade).lerp(target, weight) - turn.rotate(blade);
            old.lerp(target - turn.rotate(blade), weight)
                .lerp(carry, blend)
        } else {
            old.lerp(target - turn.rotate(blade), weight)
        };
        let collar = primary.1.lerp(support.1, 0.5);
        let span = (primary.1 - support.1).length();
        let ribs = joint(StandardBone::Hips).map(|hip| hip - collar);
        let clear = swing.map_or(0., |s| s.clear);
        let max_reach = 0.95 - 0.037 * (1. - lock);
        for pass in 0..if cut { 18 } else { 4 } {
            for (_, shoulder, palm, len) in arms {
                // Fit a single rigid handle. Swivelling the elbow cannot
                // free a forearm if its palm is already inside the ribs.
                if clear > 0.
                    && pass < 6
                    && let Some(axis) = ribs
                {
                    let offset = grip + turn.rotate(palm - old) - collar;
                    let across =
                        offset - axis * (offset.dot(axis) / axis.dot(axis).max(1e-6)).clamp(0., 1.);
                    let depth = span * 0.57 - across.length();
                    if depth > 0.
                        && let Some(out) = across.normalized()
                    {
                        grip = grip + out * (depth * weight * clear);
                    }
                }
                let centre = shoulder - turn.rotate(palm - old);
                let v = grip - centre;
                if let Some(dir) = v.normalized() {
                    let fitted = centre + dir * v.length().clamp(len * min_reach, len * max_reach);
                    // Do not pop a tightly folded guard open on the first
                    // frame of the blend or snap back on its last frame.
                    grip = if cut {
                        // The attached-point IK clamps at 98.5% reach.
                        // Never send just one hand beyond that limit even
                        // when the animation weight is tiny.
                        let soft = grip.lerp(fitted, weight);
                        centre
                            + dir
                                * (soft - centre)
                                    .length()
                                    .clamp(len * (0.47 + 0.055 * (1. - weight + clear)), len * 0.97)
                    } else {
                        fitted
                    };
                }
            }
        }
        for (side, _, palm, _) in arms {
            let goal = grip + turn.rotate(palm - old);
            if self.haft_pivots.is_some() {
                df_rig::IkPose {
                    rig: posed.rig,
                    profile: posed.profile,
                    locals: posed.locals,
                    worlds: posed.worlds,
                    placed: *posed.placed,
                }
                .reach_attached_point(side, palm, goal, 1.);
                continue;
            }
            df_rig::solve_two_bone_arm_ik(
                posed.rig,
                posed.profile,
                posed.locals,
                posed.worlds,
                posed.placed,
                goal,
                df_rig::TwoBoneIkConfig {
                    side,
                    deadzone_m: 0.,
                    full_blend_m: 0.,
                    max_reach_share: 0.975,
                },
            );
        }
        self.frame.origin = grip;
        self.frame.rotation = (turn * self.frame.rotation).normalized();
    }

    pub(super) fn pitch_to_contact(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
    ) {
        let (Some(left), Some(right)) = (
            posed.profile.node(StandardBone::LeftUpperArm),
            posed.profile.node(StandardBone::RightUpperArm),
        ) else {
            return;
        };
        let [a, b] =
            [left, right].map(|i| posed.placed.transform_point(posed.worlds[i].translation()));
        let Some(axis) = (b - a).normalized() else {
            return;
        };
        let pivot = a.lerp(b, 0.5);
        let planar = |p: Vec3| {
            let v = p - pivot;
            v - axis * v.dot(axis)
        };
        let local = crate::weapons::drawn_tip(request.meta, [self.girth.unwrap_or(1.); 2]);
        let tip = self.frame.origin + self.frame.rotation.rotate(local) * request.scale;
        let (from, to) = (planar(tip), planar(target));
        if from.length() < 0.06 || to.length() < 0.06 {
            return;
        }
        let angle = axis.dot(from.cross(to)).atan2(from.dot(to));
        let pitch = if crate::weapons::grip_class(request.meta.class, request.both_hands)
            == WeaponClass::TwoHandedHafted
        {
            // The signed planar angle wraps at a half turn. Give that
            // ambiguous orientation back to the original cut smoothly.
            let cosine = from.dot(to) / (from.length() * to.length());
            let t = ((cosine + 0.95) / 0.5).clamp(0., 1.);
            angle.clamp(-1.24, 1.24) * t * t * (3. - 2. * t)
        } else {
            angle.clamp(-1.24, 1.24)
        };
        let rotation = Quat::from_axis_angle(axis, pitch * weight);
        let world = posed.placed.rotation_quat();
        for joint in [left, right] {
            let basis = posed
                .rig
                .parent(joint)
                .map_or(world, |p| world * posed.worlds[p].rotation_quat());
            let local = &mut posed.locals[joint].rotation;
            *local = (basis.inverse() * rotation * basis * *local).normalized();
        }
        posed.rig.world_matrices(posed.locals, posed.worlds);
        self.frame.origin = pivot + rotation.rotate(self.frame.origin - pivot);
        self.frame.rotation = (rotation * self.frame.rotation).normalized();
    }
}
