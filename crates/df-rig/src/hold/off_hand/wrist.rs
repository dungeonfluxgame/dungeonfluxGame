//! Resolve an aimed grip without folding the hand back over the cuff.
//! The measured grip is the IK tip. Tilting the hand around the wrist
//! therefore moves the elbow instead of pulling the fingers off the prop.
use super::{
    ArmSide, Mat4, OffHandGrip, OffHandHold, OffHandOutcome, Posed, Quat, Rig, RigProfile,
    Transform, TwoBonePass, Vec3, WeaponHold, apply_analytic_two_bone_pass,
    recompute_subtree_worlds, steady_off_hand,
};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Turn {
    roll: f32,
    bend: Quat,
}

/// Per-grip continuity, discarded when the equipped item changes.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct GripWrists {
    primary: Option<Turn>,
    idle_arm: Option<(Vec3, Quat, [Quat; 2])>,
    idle_wrist: Option<Quat>,
    /// True only in a stationary idle. Clear at the first action frame.
    pub resting: bool,
    support: Option<Turn>,
    primary_roll: Option<f32>,
    lead: Option<[Quat; 2]>,
    swivel: Option<Quat>,
    /// Smoothed downward resting pitch bias for `TwoHandedHafted` idle transitions.
    rest_pitch: f32,
    /// Authored lateral guard as the opponent enters the reach of the prop.
    pub guard: f32,
}

impl GripWrists {
    /// Retain a consistent hand order as a staff comes from a stowed
    /// position. A crossed first pose otherwise selects the reverse grip
    /// until the item is unequipped.
    pub fn staff_carry_grip(off: &mut OffHandHold) {
        if matches!(
            off.grip,
            OffHandGrip::Closed {
                either_side: true,
                ..
            }
        ) {
            off.grip_side = off.along_m.signum();
            off.slide_m = off.slide_m.map(|slide| slide.min(off.along_m.abs() * 0.15));
        }
    }

    /// Rest the elbows below the shoulders while holding a staff or carrying
    /// a blade beside a shield. Solve to the palm centre, then rotate about
    /// that centre without changing the bounded wrist flexion.
    pub fn carry(
        &self,
        rig: &mut crate::IkPose<'_>,
        hold: &WeaponHold,
        off: Option<&OffHandHold>,
        weight: f32,
        lift: f32,
    ) {
        if weight < 0.001 {
            return;
        }
        let Some(mut pose) = Posed::new(rig.rig, rig.profile, rig.locals, rig.worlds, &rig.placed)
        else {
            return;
        };
        let (Some(main), Some(support)) = (pose.arm(hold.side), pose.arm(super::other(hold.side)))
        else {
            return;
        };
        let Some(across) = (support.shoulder - main.shoulder).normalized() else {
            return;
        };
        let Some(front) = across.cross(Vec3::UP).normalized() else {
            return;
        };
        let up = front.cross(across);
        let inv = pose.turn.inverse();
        let staff = off.is_some();
        let mut chain = main.chain;
        chain.local_tip = hold.in_hand.translation;
        let target = main.shoulder
            + (front * (if staff { 0.82 - 0.14 * lift } else { 0.71 }) - up * (0.56 - 0.22 * lift)
                + across * if staff { 0.14 } else { -0.13 })
                * main.length_m;
        apply_analytic_two_bone_pass(
            pose.rig,
            pose.profile,
            pose.locals,
            pose.worlds,
            chain,
            TwoBonePass {
                tip_target: pose.unplaced.transform_point(target),
                blend: weight,
                max_reach_share: 0.97,
                bend_toward: Some(inv.rotate(-up - across * 0.33)),
            },
        );
        let direction = if let Some(hand) = off {
            (across * 0.84 + up * (0.57 - lift * 0.21) + front * (0.22 + 0.46 * lift))
                * (hand.grip_side * hand.along_m).signum()
        } else {
            front + up * 0.41 - across * 0.32
        };
        pose.match_roll(
            (
                hold.side,
                hold.in_hand.translation,
                hold.in_hand.rotation.rotate(Vec3::UP),
            ),
            inv.rotate(direction).normalized(),
            weight,
            None,
            0.,
        );
        if let Some(off) = off
            && let OffHandGrip::Closed { grip_axis, .. } = off.grip
        {
            let frame = pose.weapon_frame(hold, &main);
            let along = (off.along_m.abs() - off.slide_m.unwrap_or(0.))
                * off.along_m.signum()
                * off.grip_side;
            let mut chain = support.chain;
            chain.local_tip = off.hold_point;
            apply_analytic_two_bone_pass(
                pose.rig,
                pose.profile,
                pose.locals,
                pose.worlds,
                chain,
                TwoBonePass {
                    tip_target: pose
                        .unplaced
                        .transform_point(frame.origin + frame.basis().1 * along),
                    blend: weight,
                    max_reach_share: 0.99,
                    bend_toward: Some(inv.rotate(across * 0.46 - up)),
                },
            );
            let axis = pose.frame_axis(hold);
            pose.match_roll(
                (off.side, off.hold_point, grip_axis),
                axis,
                weight,
                None,
                0.,
            );
        }
    }

    /// Follow an aimed pose with bounded wrist movement, then fit the
    /// support palm to the corrected shaft. Bow clips own their draw.
    #[allow(clippy::too_many_arguments, reason = "borrows grip and joints")]
    pub fn fit(
        &mut self,
        rig: &Rig,
        profile: &RigProfile,
        locals: &mut [Transform],
        worlds: &mut [Mat4],
        placed: &Mat4,
        hold: &WeaponHold,
        off: Option<&mut OffHandHold>,
        dt_s: f32,
    ) -> Option<OffHandOutcome> {
        let mut off = off;
        // The release clips can carry a full forearm turn in the wrist.
        // Fit the dominant palm before evaluating the open support hand,
        // so its target is computed from the corrected frame.
        if matches!(
            hold.class,
            crate::WeaponClass::Thrown | crate::WeaponClass::Crossbow
        ) && let Some(mut pose) = Posed::new(rig, profile, locals, worlds, placed)
        {
            pose.fit_wrist(
                hold.side,
                hold.in_hand.translation,
                hold.in_hand.rotation.rotate(Vec3::UP),
                &mut self.primary,
                dt_s,
                false,
            );
        }
        let result = off
            .as_deref_mut()
            .map(|hand| steady_off_hand(rig, profile, locals, worlds, placed, hand, dt_s));
        if super::super::aim::is_pointed(hold.class)
            && let Some(mut pose) = Posed::new(rig, profile, locals, worlds, placed)
        {
            pose.fit_wrist(
                hold.side,
                hold.in_hand.translation,
                hold.in_hand.rotation.rotate(Vec3::UP),
                &mut self.primary,
                dt_s,
                false,
            );
        }
        let off = off?;
        let result = result?;
        if let OffHandGrip::Resting { fingers, .. } = off.grip
            && let Some(mut pose) = Posed::new(rig, profile, locals, worlds, placed)
        {
            pose.fit_wrist(
                off.side,
                off.hold_point,
                fingers,
                &mut self.support,
                dt_s,
                false,
            );
        }
        if let OffHandGrip::Closed { grip_axis, .. } = off.grip
            && let Some(mut pose) = Posed::new(rig, profile, locals, worlds, placed)
        {
            let paired = hold.class == crate::weapon::WeaponClass::TwoHandedBlade;
            pose.fit_wrist(
                off.side,
                off.hold_point,
                grip_axis,
                &mut self.support,
                dt_s,
                paired,
            );
            pose.reseat(hold, off, result.weight, self, dt_s);
            if result.weight > 0. && paired {
                let goal = pose.frame_axis(hold);
                pose.match_roll(
                    (off.side, off.hold_point, grip_axis),
                    goal,
                    result.weight,
                    None,
                    dt_s,
                );
            }
        }
        Some(result)
    }
}

impl Posed<'_> {
    fn reseat(
        &mut self,
        hold: &WeaponHold,
        off: &OffHandHold,
        weight: f32,
        wrists: &mut GripWrists,
        dt_s: f32,
    ) {
        let (Some(main), Some(other)) = (self.arm(hold.side), self.arm(off.side)) else {
            return;
        };
        if weight <= 0. {
            wrists.lead = None;
            wrists.swivel = None;
            wrists.idle_arm = None;
            return;
        }
        let mut chain = other.chain;
        chain.local_tip = off.hold_point;
        // A short two-hand grip can run through a broad chest. Move the
        // pair into the shared reach of the arms and guide the support
        // elbow around the ribs, even when the imported pole crosses them.
        let mut pole = None;
        let hafted = hold.class == crate::WeaponClass::TwoHandedHafted;
        // A guard turns the entire grip out of the approach lane. Preserve
        // that rotation instead of pulling the weapon back across the target.
        let forward_fit = if hafted {
            1. - wrists.guard.clamp(0., 1.)
        } else {
            1.
        };
        if (hafted || hold.class == crate::WeaponClass::TwoHandedBlade)
            && let Some(out) = (other.shoulder - main.shoulder).normalized()
        {
            let centre = main.shoulder.lerp(other.shoulder, 0.5);
            let up = self
                .bone_at(crate::skeleton::StandardBone::Hips)
                .and_then(|hips| (centre - hips).normalized())
                .unwrap_or(Vec3::UP);
            let sign = if off.side == ArmSide::Left { 1. } else { -1. };
            if let Some(front) = (out.cross(up) * sign).normalized() {
                let frame = self.weapon_frame(hold, &main);
                let back = frame.origin;
                let depth = (back - centre).dot(front);
                let across = (back - centre).dot(out);
                let length = main.length_m;
                let elevation = (back - centre).dot(up);
                // A broad two-hand sweep can start behind the rib cage.
                // Keep lateral travel but clear the chest throughout the wind-up.
                let limit = if hafted { 1.10 } else { 0.65 };
                let shift = front * (0.72 * length - depth).clamp(0., limit * length)
                    + out * (-0.04 * length - across).clamp(0., 0.60 * length)
                    + up * (-0.36 * length - elevation).clamp(0., 0.32 * length);
                // Solve the lead elbow even at zero offset, otherwise
                // the pole pops at the boundary of the shared reach.
                {
                    let mut primary = main.chain;
                    primary.local_tip = hold.in_hand.translation;
                    apply_analytic_two_bone_pass(
                        self.rig,
                        self.profile,
                        self.locals,
                        self.worlds,
                        primary,
                        TwoBonePass {
                            tip_target: self
                                .unplaced
                                .transform_point(frame.origin + shift * weight),
                            blend: forward_fit,
                            max_reach_share: 0.975,
                            bend_toward: Some(
                                self.turn.inverse().rotate(out * -0.75 - up + front * 0.25),
                            ),
                        },
                    );
                }
                let frame = self.weapon_frame(hold, &main);
                let aimed = frame.basis().1;
                let target_pitch = if wrists.resting { 0.45 } else { 0.0 };
                let step_dt = if dt_s > 0.0 { dt_s.min(0.067) } else { 0.0 };
                let pitch_step = 2.5 * step_dt;
                let delta = (target_pitch - wrists.rest_pitch).clamp(-pitch_step, pitch_step);
                wrists.rest_pitch += delta;
                let guide = aimed
                    + front * (0.50 - aimed.dot(front)).max(0.)
                    - out * (aimed.dot(out) + 0.1).max(0.)
                    - up * wrists.rest_pitch;
                self.match_roll(
                    (
                        hold.side,
                        hold.in_hand.translation,
                        hold.in_hand.rotation.rotate(Vec3::UP),
                    ),
                    self.turn.inverse().rotate(guide).normalized(),
                    weight * forward_fit,
                    Some(&mut wrists.primary_roll),
                    dt_s,
                );
                pole = Some(
                    self.turn
                        .inverse()
                        .rotate(out * 0.55 - up * 1.15 + front * 0.25),
                );
            }
        }
        let at = |pose: &Self| {
            let frame = pose.weapon_frame(hold, &main);
            let along = (off.along_m.abs() - off.slide_m.unwrap_or(0.))
                * off.along_m.signum()
                * off.grip_side;
            frame.origin + frame.basis().1 * along
        };
        if hafted {
            // Close grips can change solution branches as a long sweep
            // crosses the chest. Bound the shoulder and forearm together in
            // parent space, then solve the support palm to that actual pose.
            let nodes = [main.chain.upper, main.chain.lower];
            let mut turns = nodes.map(|i| self.locals[i].rotation);
            if let Some(last) = wrists.lead
                && dt_s > 0.
            {
                let angle = last[0].angle_to(turns[0]).max(last[1].angle_to(turns[1]));
                let max = 5.5 * dt_s.min(0.067);
                if angle > max {
                    for i in 0..2 {
                        turns[i] = last[i].slerp(turns[i], max / angle);
                        self.locals[nodes[i]].rotation = turns[i];
                    }
                    recompute_subtree_worlds(self.rig, self.locals, self.worlds, nodes[0]);
                }
            }
            wrists.lead = Some(turns);
        }
        let mut target = at(self);
        let shoulder = self.at(chain.upper);
        if hafted && let Some(out) = (other.shoulder - main.shoulder).normalized() {
            let mid = main.shoulder.lerp(other.shoulder, 0.5);
            let up = self
                .bone_at(crate::StandardBone::Hips)
                .and_then(|hip| (mid - hip).normalized())
                .unwrap_or(Vec3::UP);
            let sign = if off.side == ArmSide::Left { 1. } else { -1. };
            if let Some(front) = (out.cross(up) * sign).normalized() {
                // A wide grip may run back toward the chest as the lead
                // wrist turns. Swivel the complete chain about its shoulder,
                // preserving both the grip spacing and the fitted wrist.
                let ray = target - main.shoulder;
                let depth = ray.dot(front);
                let shift = (other.length_m * 0.78 - depth).max(0.);
                let aim = ray
                    + front * shift
                    + out * (0.06 * other.length_m - (target - mid).dot(out)).max(0.);
                let mut turn = Quat::IDENTITY.slerp(Quat::from_to(ray, aim), weight * forward_fit);
                let max_swivel = 0.65;
                let angle = Quat::IDENTITY.angle_to(turn);
                if angle > max_swivel {
                    turn = Quat::IDENTITY.slerp(turn, max_swivel / angle);
                }
                let pre_shaft = self.weapon_frame(hold, &main).basis().1;
                let post_shaft = turn.rotate(pre_shaft);
                if pre_shaft.dot(front) >= 0.0 && post_shaft.dot(front) < -0.15 {
                    turn = Quat::IDENTITY;
                }
                if let Some(old) = wrists.swivel
                    && dt_s > 0.
                {
                    let step_dt = dt_s.min(0.067);
                    let theta = old.angle_to(turn);
                    if theta > 5.0 * step_dt {
                        turn = old.slerp(turn, 5.0 * step_dt / theta);
                    }
                }
                wrists.swivel = Some(turn);
                let node = main.chain.upper;
                let basis = self
                    .rig
                    .parent(node)
                    .map_or(self.turn, |p| self.turn * self.worlds[p].rotation_quat());
                self.locals[node].rotation =
                    (basis.inverse() * turn * basis * self.locals[node].rotation).normalized();
                recompute_subtree_worlds(self.rig, self.locals, self.worlds, node);
                target = at(self);
            }
        }
        let elbow = self.at(chain.lower);
        let grip = self
            .placed
            .transform_point(self.worlds[chain.end].transform_point(chain.local_tip));
        let reach = 0.98 * ((elbow - shoulder).length() + (grip - elbow).length());
        if (target - shoulder).length() > reach {
            // Rotate the entire dominant arm about its shoulder to bring
            // the second grip onto the support arm's reach sphere.
            let line = target - main.shoulder;
            let across = shoulder - main.shoulder;
            let denom = 2. * line.length() * across.length();
            if denom > 1e-6 {
                let delta = Quat::from_to(line, across);
                let arc = delta.angle_to(Quat::IDENTITY);
                let allowed = ((line.dot(line) + across.dot(across) - reach * reach) / denom)
                    .clamp(-1., 1.)
                    .acos();
                let angle = weight * (arc - allowed).max(0.) / arc.max(1e-5);
                let node = main.chain.upper;
                let basis = self
                    .rig
                    .parent(node)
                    .map_or(self.turn, |p| self.turn * self.worlds[p].rotation_quat());
                let rot = Quat::IDENTITY.slerp(delta, angle);
                self.locals[node].rotation =
                    (basis.inverse() * rot * basis * self.locals[node].rotation).normalized();
                recompute_subtree_worlds(self.rig, self.locals, self.worlds, node);
            }
        }
        // Settle the whole leading arm in parent space, never the prop
        // in isolation. The second palm below follows the resulting shaft.
        // Turning the root or changing size introduces no world-space lag.
        if wrists.resting
            && weight > 0.65
            && matches!(
                hold.class,
                crate::WeaponClass::TwoHandedBlade | crate::WeaponClass::Polearm
            )
        {
            // Measure in the character's root frame. Smoothing each local
            // bone independently can amplify chest movement at the palm.
            let basis = self.turn.inverse();
            let origin = self.placed.translation();
            let frame = self.weapon_frame(hold, &main);
            let point = basis.rotate(frame.origin - origin);
            let turn = basis * self.hand_turn(&main);
            let joints = [main.chain.upper, main.chain.lower];
            if let Some((prev, old, prior)) = wrists.idle_arm
                && dt_s > 0.
            {
                let step_dt = dt_s.min(0.067);
                let response = 1. - (-step_dt / 0.056).exp();
                let shift = (point - prev).length().max(1e-5);
                let speed = 0.15 * hold.wielder_height_m;
                let palm = prev.lerp(point, response.min(speed * step_dt / shift));
                let angle = old.angle_to(turn).max(1e-5);
                let rotation = old.slerp(turn, response.min(1.24 * step_dt / angle));
                let wrist = basis.rotate(self.at(main.chain.end) - frame.origin);
                let goal = palm + (rotation * turn.inverse()).rotate(wrist);
                let wrist_node = main.chain.end;
                // Carry the elbow plane into the reach pass as well. An
                // unstable bend direction otherwise winds up the wrist.
                for (j, q) in joints.into_iter().zip(prior) {
                    self.locals[j].rotation = q.slerp(self.locals[j].rotation, response);
                }
                recompute_subtree_worlds(self.rig, self.locals, self.worlds, main.chain.upper);
                let rest = self.rig.rest(wrist_node).rotation;
                self.reach(&main, origin + self.turn.rotate(goal), self.turn * rotation);
                if let Some(axis) = self.rig.rest(wrist_node).translation.normalized() {
                    let delta = self.locals[wrist_node].rotation * rest.inverse();
                    let flex = Quat::from_to(axis, delta.rotate(axis));
                    let twist = flex.inverse() * delta;
                    let limit = |q: Quat| {
                        Quat::IDENTITY
                            .slerp(q, (0.515 / q.angle_to(Quat::IDENTITY).max(0.001)).min(1.))
                    };
                    self.locals[wrist_node].rotation =
                        (limit(flex) * limit(twist) * rest).normalized();
                    recompute_subtree_worlds(self.rig, self.locals, self.worlds, wrist_node);
                }
            }
            wrists.idle_wrist = Some(self.locals[main.chain.end].rotation);
            wrists.idle_arm = Some((
                basis.rotate(self.weapon_frame(hold, &main).origin - origin),
                basis * self.hand_turn(&main),
                joints.map(|i| self.locals[i].rotation),
            ));
        } else {
            wrists.idle_arm = None;
            // Idle IK changes the local wrist after the normal bend filter.
            // Blend out of that actual turn at the start of a step or strike.
            if let Some(last) = wrists.idle_wrist.take()
                && dt_s > 0.
            {
                let step_dt = dt_s.min(0.067);
                let node = main.chain.end;
                let next = self.locals[node].rotation;
                let angle = last.angle_to(next);
                let limit = 5.7 * step_dt;
                if angle > limit {
                    let saved = self.weapon_frame(hold, &main).origin;
                    let eased = last.slerp(next, limit / angle);
                    self.locals[node].rotation = eased;
                    wrists.idle_wrist = Some(eased);
                    recompute_subtree_worlds(self.rig, self.locals, self.worlds, node);
                    let mut lead = main.chain;
                    lead.local_tip = hold.in_hand.translation;
                    apply_analytic_two_bone_pass(
                        self.rig,
                        self.profile,
                        self.locals,
                        self.worlds,
                        lead,
                        TwoBonePass {
                            tip_target: self.unplaced.transform_point(saved),
                            blend: 1.,
                            max_reach_share: 0.995,
                            bend_toward: None,
                        },
                    );
                }
            }
        }
        apply_analytic_two_bone_pass(
            self.rig,
            self.profile,
            self.locals,
            self.worlds,
            chain,
            TwoBonePass {
                tip_target: self.unplaced.transform_point(at(self)),
                // Once the fingers close on a haft the solver must seat the
                // palm completely, even during a partial animation blend.
                blend: if hafted {
                    // Seat the palm before the fingers finish curling.
                    super::smooth(weight / (super::CLOSED_AT_WEIGHT * 0.70))
                } else {
                    weight
                },
                max_reach_share: 0.995,
                bend_toward: pole,
            },
        );
    }

    fn frame_axis(&self, hold: &WeaponHold) -> Option<Vec3> {
        let main = self.arm(hold.side)?;
        Some(
            self.turn
                .inverse()
                .rotate(self.weapon_frame(hold, &main).basis().1),
        )
    }

    // Adjust pronation after moving the elbow. Turning about the line
    // to the measured palm centre keeps the contact point stationary.
    fn match_roll(
        &mut self,
        (side, point, grip_axis): (ArmSide, Vec3, Vec3),
        goal: Option<Vec3>,
        weight: f32,
        previous: Option<&mut Option<f32>>,
        dt_s: f32,
    ) {
        let (Some(arm), Some(goal)) = (self.arm(side), goal) else {
            return;
        };
        let elbow = arm.chain.lower;
        let hand = self.worlds[arm.chain.end];
        let ray = hand.transform_point(point) - self.worlds[elbow].translation();
        let Some(axis) = ray.normalized() else { return };
        let across = |v: Vec3| v - axis * axis.dot(v);
        let a = across(hand.rotation_quat().rotate(grip_axis));
        let b = across(goal);
        let angle = axis.dot(a.cross(b)).atan2(a.dot(b) + 0.015);
        let correction = if let Some(previous) = previous {
            let step = super::eased(*previous, angle.clamp(-1.35, 1.35), 6., dt_s.min(0.067));
            *previous = Some(step);
            step
        } else {
            angle
        };
        let parent = self
            .rig
            .parent(elbow)
            .map_or(Quat::IDENTITY, |p| self.worlds[p].rotation_quat());
        let turn = Quat::from_axis_angle(parent.inverse().rotate(axis), correction * weight);
        self.locals[elbow].rotation = (turn * self.locals[elbow].rotation).normalized();
        recompute_subtree_worlds(self.rig, self.locals, self.worlds, elbow);
    }

    fn fit_wrist(
        &mut self,
        side: ArmSide,
        grip: Vec3,
        shaft: Vec3,
        previous: &mut Option<Turn>,
        dt_s: f32,
        paired_support: bool,
    ) {
        let Some(arm) = self.arm(side) else { return };
        let mut chain = arm.chain;
        let hand = chain.end;
        if self.rig.parent(hand) != Some(chain.lower) {
            return;
        }
        let rest = self.rig.rest(hand);
        let Some(axis) = rest.translation.normalized() else {
            return;
        };
        let goal = self.worlds[hand].transform_point(grip);
        let natural = rest.rotation.rotate(shaft);
        let intended = self.locals[hand].rotation.rotate(shaft);
        // Axial rotation belongs to the forearm. Near parallel or
        // opposite vectors the grip gives no reliable roll cue. Bias
        // toward neutral continuously instead of flipping by half a turn.
        let radial = |v: Vec3| v - axis * v.dot(axis);
        let a = radial(natural);
        let b = radial(intended);
        let cross = axis.dot(a.cross(b));
        let roll = cross.atan2(a.dot(b).max(0.0) + 0.25).clamp(-1.15, 1.15);
        let turn = Quat::from_axis_angle(axis, roll);
        let swing = Quat::from_to(natural, turn.inverse().rotate(intended));
        let angle = swing.angle_to(Quat::IDENTITY);
        let bend = if paired_support && let Some(hinge) = axis.cross(natural).normalized() {
            Quat::from_axis_angle(hinge, 0.39)
        } else {
            Quat::IDENTITY.slerp(swing, (0.51 / angle.max(0.001)).min(1.))
        };
        let mut next = Turn { roll, bend };
        if let Some(last) = *previous
            && dt_s > 0.0
        {
            let step_dt = dt_s.min(0.067);
            let share = 1. - (-step_dt / 0.055).exp();
            next.roll =
                last.roll + ((roll - last.roll) * share).clamp(-step_dt * 6., step_dt * 6.);
            next.bend = last.bend.slerp(
                bend,
                share.min(step_dt * 6. / last.bend.angle_to(bend).max(0.001)),
            );
        }
        *previous = Some(next);
        let forearm = &mut self.locals[chain.lower].rotation;
        *forearm = (*forearm * Quat::from_axis_angle(axis, next.roll)).normalized();
        self.locals[hand].rotation = (next.bend * rest.rotation).normalized();
        recompute_subtree_worlds(self.rig, self.locals, self.worlds, chain.lower);
        chain.local_tip = grip;
        apply_analytic_two_bone_pass(
            self.rig,
            self.profile,
            self.locals,
            self.worlds,
            chain,
            TwoBonePass {
                tip_target: goal,
                blend: 1.,
                max_reach_share: 0.992,
                bend_toward: None,
            },
        );
    }
}
