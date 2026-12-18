use df_rig::{ArmSide, Mat4, Quat, RigProfile, StandardBone, Vec3, WeaponClass};

use super::{HeldPose, HoldRequest, PosedRig, hand_bone, other};

/// Guide the last part of the motion along the authored cut. A fixed
/// chest target makes every cut converge on a straight jab for several
/// frames. Use a near-side contact, with sweep scaled to both bodies.
pub(crate) fn single_cut(
    key: &str,
    target: Vec3,
    heading: f32,
    heights: [f32; 2],
    seconds: f32,
) -> Option<Vec3> {
    let [actor, defender] = heights;
    let reach = actor.min(defender).max(0.01);
    let t = (seconds / 0.17).clamp(-1., 1.);
    let (side, up) = match key {
        "slash" | "strike_right_to_left" => (0.43 * t, 0.042 - 0.12 * t),
        "strike_left_to_right" => (-0.43 * t, 0.02 - 0.09 * t),
        "opportunity_strike" | "strike_up" => (-0.24 * t, -0.073 + 0.34 * t),
        "overhead_strike" | "strike_down" => (0.045 * t, 0.052 - 0.44 * t),
        "thrust" => (0., -0.015),
        _ => return None,
    };
    let forward = Vec3::new(heading.sin(), 0., heading.cos());
    let across = Vec3::new(forward.z, 0., -forward.x);
    Some(target - forward * (0.075 * defender) + (across * side + Vec3::UP * up) * reach)
}

/// A bare-hand loop has no grip spacing. Set the shoulders before
/// measuring reach, then use the same palm targets as a carried staff.
pub(crate) fn preview_carry(
    pose: &mut df_rig::StandardPose,
    class: WeaponClass,
    clip: &str,
    time_s: f32,
) -> (f32, f32) {
    if matches!(clip, "walk" | "run" | "noble_walk")
        || (class != WeaponClass::Crossbow && clip == "combat_idle")
        || (class == WeaponClass::Staff && clip == "cast")
    {
        let lift = if clip == "cast" { 0.85 } else { 0. };
        crate::animator::Animator::staff_guard(pose, 1., lift, (time_s * 3.1).sin());
        return (1., lift);
    }
    (0., 0.)
}

/// A short reach can put the elbow above both shoulder and palm. The
/// hinge still bends forwards in bone space, but the whole arm has rolled
/// upside down. Swivel it around the live shoulder-to-contact line before
/// the continuity pass. Leave the wrist, fingers and hinge angles intact.
pub(crate) fn guide_short_arm(ik: &mut PosedRig<'_>, side: ArmSide, point: Vec3) {
    use StandardBone::*;
    let (arm, elbow, other_arm) = match side {
        ArmSide::Right => (RightUpperArm, RightLowerArm, LeftUpperArm),
        ArmSide::Left => (LeftUpperArm, LeftLowerArm, RightUpperArm),
    };
    let joint = |bone| ik.profile.node(bone);
    let (Some(a), Some(e), Some(o), Some(h), Some(inv)) = (
        joint(arm),
        joint(elbow),
        joint(other_arm),
        joint(Hips),
        ik.placed.inverse_affine(),
    ) else {
        return;
    };
    let at = |i: usize| ik.worlds[i].translation();
    let shoulder = at(a);
    let (Some(axis), Some(out), Some(down)) = (
        (inv.transform_point(point) - shoulder).normalized(),
        (shoulder - at(o)).normalized(),
        (at(h) - (shoulder + at(o)) * 0.5).normalized(),
    ) else {
        return;
    };
    let back = down.cross(out) * if side == ArmSide::Right { 1. } else { -1. };
    let project = |v: Vec3| v - axis * axis.dot(v);
    let Some(raw) = project(at(e) - shoulder).normalized() else {
        return;
    };
    // The forearm can still lead or trail the authored cut. Bias the
    // plane down and out, then towards the back as the arm drops.
    let low = project(down + out * 0.52 + back * 0.46);
    let Some(guide) = low.normalized() else {
        return;
    };
    let Some(pole) = (guide + raw * 0.36).normalized() else {
        return;
    };
    let angle = axis.dot(raw.cross(pole)).atan2(raw.dot(pole));
    let parent = ik
        .rig
        .parent(a)
        .map_or(Quat::IDENTITY, |p| ik.worlds[p].rotation_quat());
    let turn = Quat::from_axis_angle(axis, angle * (low.length() * 4.).min(1.));
    ik.locals[a].rotation = (parent.inverse() * turn * parent * ik.locals[a].rotation).normalized();
    ik.rig.world_matrices(ik.locals, ik.worlds);
}

impl HeldPose {
    /// A bowstring, a strapped shield and a second grip each have
    /// their own constraints. Only relax a genuinely unused wrist.
    pub(crate) fn free_hand(held: &[Self]) -> Option<ArmSide> {
        let [item] = held else { return None };
        (item.girth.is_some() && item.off_hand.is_none()).then(|| other(item.side))
    }

    /// Main and supporting curl centres after skinning transforms.
    pub(crate) fn haft_palms(
        &self,
        profile: &RigProfile,
        worlds: &[Mat4],
        placed: &Mat4,
    ) -> Option<[Vec3; 2]> {
        let pivots = self.haft_pivots?;
        let point =
            |side| {
                let bone = worlds.get(profile.node(hand_bone(side))?)?;
                Some(placed.transform_point(
                    bone.transform_point(pivots[usize::from(side == ArmSide::Left)]),
                ))
            };
        Some([point(self.side)?, point(other(self.side))?])
    }

    /// Hands whose wrist angles were already fitted to a handle.
    /// Straps and bowstrings use their own constraints.
    pub(crate) fn gripping(held: &[Self]) -> [bool; 2] {
        let mut gripping = [false; 2];
        for item in held.iter().filter(|p| p.girth.is_some()) {
            let primary = usize::from(item.side == ArmSide::Left);
            gripping[primary] = true;
            gripping[1 - primary] |= item.off_hand.is_some();
        }
        gripping
    }

    /// Redirect a strike in the last part of its approach. Turn the posed
    /// arm (upper body for two hands) and the fitted props as a unit. This
    /// keeps finger contact, elbow bend and limb lengths from the take.
    pub(crate) fn stage_contact(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
    ) {
        Self::stage_point(held, posed, request, target, weight, 1.);
    }

    pub(crate) fn stage_crossing(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        bind: crate::animator::Crossing,
    ) {
        Self::stage_point(
            held,
            posed,
            request,
            bind.point,
            bind.share,
            crate::animator::Crossing::EDGE_SHARE,
        );
    }

    fn stage_point(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
        fraction: f32,
    ) {
        let Some(grip) = held.iter_mut().find(|h| h.slot == request.slot) else {
            return;
        };
        // Both shoulder centres lie on one axis. Rotating the two upper
        // arms about that axis moves the entire grip rigidly without
        // changing either elbow, wrist or the distance between the palms.
        if request.both_hands && request.meta.class == WeaponClass::Polearm {
            grip.pitch_to_contact(posed, request, target, weight);
        }
        let bone = if request.both_hands {
            StandardBone::Chest
        } else if grip.side == ArmSide::Left {
            StandardBone::LeftUpperArm
        } else {
            StandardBone::RightUpperArm
        };
        let Some(joint) = posed.profile.node(bone) else {
            return;
        };
        let pivot = posed
            .placed
            .transform_point(posed.worlds[joint].translation());
        let local = crate::weapons::drawn_tip(request.meta, [grip.girth.unwrap_or(1.); 2]);
        let tip = grip.frame.origin + grip.frame.rotation.rotate(local) * request.scale;
        let (Some(ray), Some(line)) = ((tip - pivot).normalized(), (target - pivot).normalized())
        else {
            return;
        };
        let rotation = Quat::from_to(ray, line);
        let angle = rotation.angle_to(Quat::IDENTITY);
        let limit = if request.both_hands { 0.52 } else { 1.16 };
        let turn = Quat::IDENTITY.slerp(rotation, weight * (limit / angle.max(0.001)).min(1.));
        let parent = |index| {
            let world = posed.placed.rotation_quat();
            posed
                .rig
                .parent(index)
                .map_or(world, |p| world * posed.worlds[p].rotation_quat())
        };
        if request.both_hands
            && let Some(neck) = posed.profile.node(StandardBone::Neck)
        {
            let basis = parent(neck);
            let old = posed.locals[neck].rotation;
            posed.locals[neck].rotation =
                (basis.inverse() * turn.inverse() * basis * old).normalized();
        }
        let basis = parent(joint);
        let old = posed.locals[joint].rotation;
        posed.locals[joint].rotation = (basis.inverse() * turn * basis * old).normalized();
        posed.rig.world_matrices(posed.locals, posed.worlds);
        for item in held
            .iter_mut()
            .filter(|item| request.both_hands || item.slot == request.slot)
        {
            item.frame.origin = pivot + turn.rotate(item.frame.origin - pivot);
            item.frame.rotation = (turn * item.frame.rotation).normalized();
        }
        if request.both_hands
            && request.meta.class == WeaponClass::Polearm
            && let Some(grip) = held.iter_mut().find(|item| item.slot == request.slot)
        {
            grip.reach_pair(posed, request, target, weight, fraction, None);
        }
        if request.meta.class == WeaponClass::Dagger
            && let Some(grip) = held.iter_mut().find(|item| item.slot == request.slot)
        {
            let point = grip.frame.origin + grip.frame.rotation.rotate(local) * request.scale;
            let mut pose = df_rig::IkPose {
                rig: posed.rig,
                profile: posed.profile,
                locals: posed.locals,
                worlds: posed.worlds,
                placed: *posed.placed,
            };
            if let Some(delta) = pose.reach_attached_point(grip.side, point, target, weight) {
                grip.frame.origin = delta.origin + delta.rotation.rotate(grip.frame.origin);
                grip.frame.rotation = (delta.rotation * grip.frame.rotation).normalized();
            }
        }
    }

    /// On a connecting blow a high guard across the centre reads as a
    /// successful block. Let it slip toward the outside of the weapon arm.
    /// Carry the whole chain together, preserving the grip and elbow bend.
    pub(crate) fn open_guard(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        incoming: Vec3,
        age: f32,
        floor: f32,
    ) {
        if !(-0.235..0.435).contains(&age)
            || !matches!(
                request.meta.class,
                WeaponClass::OneHandedBlade
                    | WeaponClass::TwoHandedBlade
                    | WeaponClass::OneHandedHafted
                    | WeaponClass::Dagger
            )
            || (request.both_hands && self.off_hand.is_none())
        {
            return;
        }
        let Some(near) = Vec3::new(incoming.x, 0., incoming.z).normalized() else {
            return;
        };
        let (bone, other_arm) = if self.side == ArmSide::Right {
            (StandardBone::RightUpperArm, StandardBone::LeftUpperArm)
        } else {
            (StandardBone::LeftUpperArm, StandardBone::RightUpperArm)
        };
        let (Some(joint), Some(other)) = (posed.profile.node(bone), posed.profile.node(other_arm))
        else {
            return;
        };
        let at = |i: usize| posed.placed.transform_point(posed.worlds[i].translation());
        let pivot = at(joint);
        let wide = pivot - at(other);
        let span = wide.length().max(0.001);
        let local = crate::weapons::drawn_tip(request.meta, [self.girth.unwrap_or(1.); 2]);
        let tip = self.frame.origin + self.frame.rotation.rotate(local) * request.scale;
        let ray = tip - pivot;
        let ease = |v: f32| {
            let t = v.clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let load = ease((age + 0.235) / 0.218) * (1. - ease((age - 0.072) / 0.363));
        let weight = load * ease(ray.dot(near) / span) * ease((ray.y / span + 0.88) / 0.86);
        if weight < 0.001 {
            return;
        }
        let outward = if near.cross(Vec3::UP).dot(wide) >= 0. {
            1.
        } else {
            -1.
        };
        let Some(axis) = wide.normalized() else {
            return;
        };
        let turn = |w: f32| {
            if request.both_hands {
                // Both shoulder pivots lie on this axis. Swinging about
                // it preserves the distance between the two grip points.
                Quat::from_axis_angle(axis, axis.dot(Vec3::UP.cross(near)) * w * 0.64)
            } else {
                Quat::from_axis_angle(Vec3::UP, -outward * w * 0.33)
                    * Quat::from_axis_angle(Vec3::UP.cross(near), w * 0.56)
            }
        };
        let mut rotation = turn(weight);
        let radius = span * 0.16;
        let low = |rotation: Quat| pivot.y + rotation.rotate(ray).y;
        if low(rotation) < floor + radius {
            let mut a = 0.;
            let mut b = weight;
            for _ in 0..6 {
                let mid = (a + b) * 0.5;
                if low(turn(mid)) < floor + radius {
                    b = mid;
                } else {
                    a = mid;
                }
            }
            rotation = turn(a);
        }
        for arm in std::iter::once(joint).chain(request.both_hands.then_some(other)) {
            let parent = posed.placed.rotation_quat()
                * posed
                    .rig
                    .parent(arm)
                    .map_or(Quat::IDENTITY, |i| posed.worlds[i].rotation_quat());
            let before = posed.locals[arm].rotation;
            posed.locals[arm].rotation =
                (parent.inverse() * rotation * parent * before).normalized();
        }
        posed.rig.world_matrices(posed.locals, posed.worlds);
        self.frame.origin = pivot + rotation.rotate(self.frame.origin - pivot);
        self.frame.rotation = (rotation * self.frame.rotation).normalized();
    }

    /// Blend the hinge pivot from the wrist to the rendered tip as the
    /// short strike lands, then hand it back to the source clip.
    pub(crate) fn contact_pivot(
        &self,
        posed: &PosedRig<'_>,
        request: &HoldRequest<'_>,
        weight: f32,
    ) -> Option<(ArmSide, Vec3)> {
        let joint = posed.profile.node(hand_bone(self.side))?;
        let wrist = posed
            .placed
            .transform_point(posed.worlds.get(joint)?.translation());
        let local = crate::weapons::drawn_tip(request.meta, [self.girth.unwrap_or(1.); 2]);
        let tip = self.frame.origin + self.frame.rotation.rotate(local) * request.scale;
        Some((self.side, wrist.lerp(tip, weight)))
    }
}
