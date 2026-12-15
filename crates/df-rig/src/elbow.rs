//! Post-IK elbow hinges. Work in skeleton space, independent of world
//! heading and scale. Keep wrist position and rotation wherever reachable.
use crate::solver::recompute_subtree_worlds;
use crate::{ELBOW_MAX_FLEXION_DEG, IkPose, Quat, StandardBone, Vec3};

#[derive(Clone, Copy, Debug)]
struct Plane {
    axis: Vec3,
    pole: Vec3,
    time: f64,
}

/// Per-actor bend continuity for the last pass before skinning.
#[derive(Clone, Copy, Debug, Default)]
pub struct ElbowGuard {
    arms: [Option<Plane>; 2],
    free_wrist: Option<(usize, f64, Quat)>,
}

fn projected(v: Vec3, axis: Vec3) -> Option<Vec3> {
    (v - axis * v.dot(axis)).normalized()
}

fn angle(a: Vec3, b: Vec3, axis: Vec3) -> f32 {
    axis.dot(a.cross(b)).atan2(a.dot(b))
}

impl ElbowGuard {
    /// Run after the hands have been fitted. Discard history when changing
    /// actors or discontinuously seeking the animation.
    pub fn apply(&mut self, pose: &mut IkPose<'_>, now_ms: f64) {
        self.apply_with_support(pose, now_ms, None);
    }

    /// A supporting hand can swivel about the grip. Keep its fitted
    /// wrist angle as the elbow moves, pivoting at the palm instead.
    pub fn apply_with_support(
        &mut self,
        pose: &mut IkPose<'_>,
        now_ms: f64,
        support: Option<crate::ArmSide>,
    ) {
        let pivot = support.and_then(|side| {
            let (_, _, hand, socket) = crate::solver::arm_bones(side);
            Some((hand, pose.profile.socket_local_offset(socket)?))
        });
        self.adjust(pose, now_ms, pivot);
    }

    /// Preserve fitted wrist angles by rotating each forearm about
    /// its own palm contact. A two-hand grip needs both constraints.
    pub fn apply_grips(&mut self, pose: &mut IkPose<'_>, now_ms: f64, gripping: [bool; 2]) {
        self.apply_weapon_grips(pose, now_ms, gripping, None);
    }

    /// The two-handed haft solve can swivel around both palms. Polearm
    /// crossings and exact thrusts must retain their already fitted pivots.
    pub fn apply_weapon_grips(
        &mut self,
        pose: &mut IkPose<'_>,
        now_ms: f64,
        gripping: [bool; 2],
        class: Option<crate::WeaponClass>,
    ) {
        let pivots = [crate::ArmSide::Right, crate::ArmSide::Left].map(|side| {
            let (_, _, _, socket) = crate::solver::arm_bones(side);
            gripping[usize::from(side == crate::ArmSide::Left)]
                .then(|| pose.profile.socket_local_offset(socket))
                .flatten()
        });
        self.guard_pivots(
            pose,
            now_ms,
            pivots,
            gripping == [true, true] && class == Some(crate::WeaponClass::TwoHandedHafted),
        );
    }

    /// Rotate around the centres of the closed fingers, in right and
    /// left hand bone space. Both palms share a rigid handle.
    pub fn apply_measured_grips(&mut self, pose: &mut IkPose<'_>, now_ms: f64, pivots: [Vec3; 2]) {
        self.guard_pivots(pose, now_ms, pivots.map(Some), true);
    }

    fn guard_pivots(
        &mut self,
        pose: &mut IkPose<'_>,
        now_ms: f64,
        pivots: [Option<Vec3>; 2],
        shared: bool,
    ) {
        for ((previous, side), pivot) in self
            .arms
            .iter_mut()
            .zip([crate::ArmSide::Right, crate::ArmSide::Left])
            .zip(pivots)
        {
            let (upper, lower, hand, _) = crate::solver::arm_bones(side);
            *previous = guard_arm(pose, [upper, lower, hand], *previous, now_ms, pivot, shared);
        }
    }

    /// A mirrored take can leave the empty hand counter-rotating by a
    /// whole forearm turn after the hinge correction. Relax only that
    /// wrist, relative to this rig's bind pose. Its position, the elbow
    /// and the opposite palm stay fixed.
    pub fn settle_free_wrist(
        &mut self,
        pose: &mut IkPose<'_>,
        now_ms: f64,
        free: Option<crate::ArmSide>,
    ) {
        let history = self.free_wrist.take();
        let Some(side) = free else { return };
        let (_, _, bone, _) = crate::solver::arm_bones(side);
        let Some(hand) = pose.profile.node(bone) else {
            return;
        };
        let rest = pose.rig.rest(hand).rotation;
        let raw = pose.locals[hand].rotation;
        let angle = rest.angle_to(raw);
        // Preserve small gestures. Ease smoothly from 28 to 44 degrees
        // of combined swing and twist instead of a sudden hard stop.
        let start = 28_f32.to_radians();
        let span = 16_f32.to_radians();
        let mut target = if angle > start {
            let soft = start + span * ((angle - start) / span).tanh();
            rest.slerp(raw, soft / angle)
        } else {
            raw
        };
        if let Some((joint, time, prev)) = history
            && joint == hand
            && now_ms > time
            && now_ms - time <= 500.0
        {
            let dt = ((now_ms - time) as f32 * 0.001).min(0.067);
            let step = prev.angle_to(target);
            if step > 6. * dt && step > 1e-6 {
                target = prev.slerp(target, 6. * dt / step);
            }
        }
        self.free_wrist = Some((hand, now_ms, target));
        pose.locals[hand].rotation = target;
        recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, hand);
    }

    /// Preserve a fitted wrist and the world-space end of a held prop
    /// through the hinge pass. Only the gripping arm pivots about that point.
    pub fn apply_at_contact(
        &mut self,
        pose: &mut IkPose<'_>,
        now_ms: f64,
        side: crate::ArmSide,
        point: Vec3,
    ) {
        let hand = crate::solver::arm_bones(side).2;
        let pivot = pose.profile.node(hand).and_then(|i| {
            let m = pose.placed * *pose.worlds.get(i)?;
            Some((hand, m.inverse_affine()?.transform_point(point)))
        });
        self.adjust(pose, now_ms, pivot);
    }

    fn adjust(&mut self, pose: &mut IkPose<'_>, now_ms: f64, pivot: Option<(StandardBone, Vec3)>) {
        use StandardBone::*;
        for (previous, bones) in self.arms.iter_mut().zip([
            [RightUpperArm, RightLowerArm, RightHand],
            [LeftUpperArm, LeftLowerArm, LeftHand],
        ]) {
            let palm = pivot
                .filter(|(hand, _)| *hand == bones[2])
                .map(|(_, offset)| offset);
            *previous = guard_arm(pose, bones, *previous, now_ms, palm, false);
        }
    }
}

/// Swivel a folded arm about its shoulder-to-grip line. Use shoulder
/// separation as the scale of the rib cage, including for small rigs.
/// Neither the wrist target nor the foot placement changes.
fn clear_ribs(
    pose: &IkPose<'_>,
    shoulder: Vec3,
    hand: Vec3,
    axis: Vec3,
    raw: Vec3,
    pole: Vec3,
    last: Option<Vec3>,
) -> Vec3 {
    use StandardBone::*;
    let joint = |bone| {
        pose.profile
            .node(bone)
            .map(|i| pose.worlds[i].translation())
    };
    let (Some(a), Some(b), Some(hips)) = (joint(LeftUpperArm), joint(RightUpperArm), joint(Hips))
    else {
        return pole;
    };
    let chest = (a + b) * 0.5;
    let trunk = hips - chest;
    let span = (a - b).length();
    let len2 = trunk.dot(trunk);
    let radius = (raw - axis * raw.dot(axis)).length();
    if span < 1e-5 || len2 < 1e-9 || radius < 0.035 * span {
        return pole;
    }
    let outer = (shoulder - chest) * (2. / span);
    let centre = shoulder + axis * (raw.dot(axis));
    let distance = |p: Vec3| {
        let d = p - chest;
        (d - trunk * (d.dot(trunk) / len2).clamp(0., 1.)).length() / span
    };
    let clearance = |dir: Vec3| {
        let elbow = centre + dir * radius;
        distance(elbow).min(distance(elbow.lerp(hand, 0.42)) + 0.035)
    };
    if clearance(pole) >= 0.59 && last.is_none_or(|p| clearance(p) >= 0.52) {
        return pole;
    }
    let cost = |p: Vec3| {
        let depth = (0.59 - clearance(p)).max(0.);
        60. * depth * depth
            + 0.17 * (1. - p.dot(pole))
            + 0.24 * (1. - p.dot(outer))
            + last.map_or(0., |prev| 0.8 * (1. - p.dot(prev)))
    };
    // Find which side clears the body, then refine continuously
    // around that solution to avoid quantised jumps as the torso turns.
    let mut best = pole;
    let mut score = cost(pole);
    let mut step = std::f32::consts::TAU / 16.;
    let (sin, cos) = step.sin_cos();
    let mut p = pole;
    for _ in 1..16 {
        p = p * cos + axis.cross(p) * sin;
        let candidate = cost(p);
        if candidate < score {
            best = p;
            score = candidate;
        }
    }
    for _ in 0..5 {
        step *= 0.5;
        let (s, c) = step.sin_cos();
        let turn = axis.cross(best) * s;
        for p in [best * c + turn, best * c - turn] {
            let candidate = cost(p);
            if candidate < score {
                best = p;
                score = candidate;
            }
        }
    }
    best.normalized().unwrap_or(pole)
}

fn guard_arm(
    pose: &mut IkPose<'_>,
    bones: [StandardBone; 3],
    previous: Option<Plane>,
    time: f64,
    palm: Option<Vec3>,
    shared_grip: bool,
) -> Option<Plane> {
    let [a, b, c] = bones;
    let [upper, lower, hand] = [
        pose.profile.node(a)?,
        pose.profile.node(b)?,
        pose.profile.node(c)?,
    ];
    let [s, e, w] = [upper, lower, hand].map(|n| pose.worlds[n].translation());
    let forearm = (w - e).normalized()?;
    let w = palm.map_or(w, |p| pose.worlds[hand].transform_point(p));
    let (u, v) = (e - s, w - e);
    let (l, r) = (u.length(), v.length());
    let (along, next) = (u.normalized()?, v.normalized()?);
    let axis = (w - s).normalized().unwrap_or(along);
    // Swing the upper arm onto the reach line without twisting it. Its
    // standard +Z points into the natural fold on BOTH mirrored limbs.
    let front = pose.profile.bone_front(a, pose.worlds)?;
    let align = Quat::from_to(along, axis);
    let natural = projected(-align.rotate(front), axis)?;
    let raw = u - axis * u.dot(axis);
    let mut pole = raw.normalized().unwrap_or(natural);
    let history = previous
        .filter(|p| time > p.time && time - p.time <= 500.0)
        .and_then(|p| {
            let carried = Quat::from_to(p.axis, axis).rotate(p.pole);
            Some((
                projected(carried, axis)?,
                ((time - p.time) as f32 * 0.001).min(0.067),
            ))
        });
    // A palm solve can roll the upper-arm frame across the hinge while
    // the physical elbow continues its arc. Keep that measured plane and
    // correct the upper-arm roll below. Forcing the pole to the opposite
    // side here folds a planted wrist backwards to preserve the grip.
    let continuous = history.is_some_and(|(last, _)| last.dot(pole) > 0.80);
    if (pole.dot(natural) < 0. && !continuous) || raw.length() < 0.025 * l {
        pole = natural;
    }
    if let Some((last, dt)) = history {
        let rate = if raw.length() < 0.055 * l { 3. } else { 12. };
        let step = (dt * rate).min(0.85);
        pole = Quat::from_axis_angle(axis, angle(last, pole, axis).clamp(-step, step)).rotate(last);
    }
    // A rotating torso can overtake the filtered pole. Check the
    // position the mesh will actually use, keeping history in the cost.
    if shared_grip && palm.is_some() {
        pole = clear_ribs(pose, s, w, axis, u, pole, history.map(|(p, _)| p));
    }
    // Reconstruct the triangle from measured lengths. Only a fold past
    // the anatomical stop requires relaxing the wrist target.
    let limit = ELBOW_MAX_FLEXION_DEG.to_radians().cos();
    let min = (l * l + r * r + 2. * l * r * limit).max(0.).sqrt();
    let triangle = |distance: f32| {
        let x = ((distance * distance + l * l - r * r) / (2. * distance)).clamp(-l, l);
        let y = (l * l - x * x).max(0.).sqrt();
        let upper = axis * x + pole * y;
        let lower = axis * distance - upper;
        (x, y, upper * (1. / l), Quat::from_to(next, lower))
    };
    let distance = (w - s).length().clamp(min, l + r);
    let mut fit = triangle(distance);
    // A palm lies off the forearm axis. Keep the exact contact unless
    // the actual elbow overfolds, then open it just enough to meet the
    // stop without snapping the fitted wrist back to a world rotation.
    if palm.is_some() && fit.2.dot(fit.3.rotate(forearm)) < limit {
        let (mut lo, mut hi) = (distance, l + r);
        for _ in 0..10 {
            let mid = 0.5 * (lo + hi);
            let (_, _, line, turn) = triangle(mid);
            if line.dot(turn.rotate(forearm)) < limit {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        fit = triangle(hi);
    }
    let (x, y, want, mut lower_delta) = fit;
    let swing = Quat::from_to(along, want);
    let from = projected(swing.rotate(front), want)?;
    let hinge = |lower_turn: Quat| {
        let into = if palm.is_some() {
            projected(lower_turn.rotate(forearm), want).unwrap_or(axis * y - pole * x)
        } else {
            (axis * y - pole * x).normalized()?
        };
        Some(Quat::from_axis_angle(want, angle(from, into, want)) * swing)
    };
    let mut upper_delta = hinge(lower_delta)?;
    // Once the elbow is on the correct side, a tight grip can still
    // wind the forearm around its own axis. Unwind about the line to the
    // palm, preserving its position and the fitted local wrist rotation.
    if palm.is_some() && pose.rig.parent(lower) == Some(upper) {
        let neutral = pose.worlds[upper].rotation_quat() * pose.rig.rest(lower).rotation;
        let lower_frame = pose.worlds[lower].rotation_quat();
        let around = lower_delta.rotate(next);
        for _ in 0..3 {
            let q = (lower_delta * lower_frame * (upper_delta * neutral).inverse()).normalized();
            let sin = Vec3::new(q.x, q.y, q.z).dot(lower_delta.rotate(forearm));
            let twist = 2. * (sin * q.w.signum()).atan2(q.w.abs());
            // A deeply flexed arm may already be at the requested
            // bend with almost no twist left in the mesh. Protect the
            // wrist in that case instead of rotating a pinned parry.
            let flex = want.dot(lower_delta.rotate(forearm)).clamp(-1., 1.).acos();
            let excess_turn = q.angle_to(Quat::IDENTITY) - flex;
            let u = ((excess_turn - 0.08) / 0.38).clamp(0., 1.);
            let excess = (twist - twist.clamp(-1.32, 1.32)) * u * u * (3. - 2. * u);
            if excess.abs() < 0.005 {
                break;
            }
            let turn = Quat::from_axis_angle(around, -excess) * lower_delta;
            if want.dot(turn.rotate(forearm)) < limit {
                break;
            }
            lower_delta = turn;
            upper_delta = hinge(lower_delta)?;
        }
    }
    let hand_delta = if palm.is_some() {
        lower_delta
    } else {
        Quat::IDENTITY
    };
    // Preserve the downstream world turns, including rigs with intermediate
    // twist nodes. The prop stays in the same fingers after correcting roll.
    for (node, delta, parent_delta) in [
        (upper, upper_delta, Quat::IDENTITY),
        (lower, lower_delta, upper_delta),
        (hand, hand_delta, lower_delta),
    ] {
        let parent = pose
            .rig
            .parent(node)
            .map_or(Quat::IDENTITY, |p| pose.worlds[p].rotation_quat());
        let turn = parent.inverse() * parent_delta.inverse() * delta * parent;
        pose.locals[node].rotation = (turn * pose.locals[node].rotation).normalized();
    }
    recompute_subtree_worlds(pose.rig, pose.locals, pose.worlds, upper);
    Some(Plane { axis, pole, time })
}
