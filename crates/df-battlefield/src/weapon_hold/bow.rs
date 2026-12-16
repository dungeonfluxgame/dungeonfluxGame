#[cfg(any(target_arch = "wasm32", test))]
use df_rig::{ArmSide, Quat, StandardBone, WeaponSocket};
use df_rig::{SocketFrame, Vec3, WeaponMeta};

#[cfg(any(target_arch = "wasm32", test))]
use super::{FigureHands, HeldPose, HoldRequest, PosedRig, other};

/// The farthest a bow's string is drawn back from its rest, in bow lengths: a string hand
/// farther off is not on the string.
const MOST_DRAW_LENGTHS: f32 = 0.6;

#[cfg(any(target_arch = "wasm32", test))]
impl PosedRig<'_> {
    /// Open the shoulder line before either arm is solved. A square-on take
    /// leaves the wrist unreachable and the grip retracts just before release.
    /// Use the current rig's own shoulders. Keep the gaze and feet planted.
    pub(crate) fn present_draw(&mut self, side: ArmSide, target: Vec3, share: f32) {
        if share <= 0. {
            return;
        }
        let (Some(spine), Some(neck), Some(left), Some(right)) = (
            self.profile.node(StandardBone::Spine),
            self.profile.node(StandardBone::Neck),
            self.profile.node(StandardBone::LeftUpperArm),
            self.profile.node(StandardBone::RightUpperArm),
        ) else {
            return;
        };
        let point = |node: usize| self.placed.transform_point(self.worlds[node].translation());
        let flat = |v: Vec3| Vec3::new(v.x, 0., v.z).normalized();
        let (a, b) = if side == ArmSide::Left {
            (point(left), point(right))
        } else {
            (point(right), point(left))
        };
        let (Some(axis), Some(towards)) = (flat(a - b), flat(target - a.lerp(b, 0.5))) else {
            return;
        };
        let angle = Vec3::UP.dot(axis.cross(towards)).atan2(axis.dot(towards));
        // Retain the authored three-quarter angle once the front shoulder
        // leads. Limit the correction on extreme side and rear targets.
        let amount = (angle.abs() - 0.56).clamp(0., 1.04) * angle.signum() * share.clamp(0., 1.);
        if amount.abs() < 0.0001 {
            return;
        }
        let swing = Quat::from_axis_angle(Vec3::UP, amount);
        let world = self.placed.rotation_quat();
        for (node, turn) in [(neck, swing.inverse()), (spine, swing)] {
            let basis = self
                .rig
                .parent(node)
                .map_or(world, |p| world * self.worlds[p].rotation_quat());
            let q = &mut self.locals[node].rotation;
            *q = (basis.inverse() * turn * basis * *q).normalized();
        }
        self.rig.world_matrices(self.locals, self.worlds);
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl HeldPose {
    /// Turn both arms together at the spine. The grip, the rest and the
    /// nock stay rigid relative to the torso, and the hips and feet stay put.
    pub(crate) fn sight_bow(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        hands: &FigureHands,
        target: Vec3,
        share: f32,
    ) {
        let Some(spine) = posed.profile.node(StandardBone::Spine) else {
            return;
        };
        let socket = match self.side {
            ArmSide::Left => WeaponSocket::RightHand,
            ArmSide::Right => WeaponSocket::LeftHand,
        };
        let placement = posed.placed.rotation_quat();
        let hand = hands
            .string_point(other(self.side), posed.profile, posed.worlds, posed.placed)
            .or_else(|| {
                posed
                    .profile
                    .socket_frame(socket, posed.worlds, posed.placed, placement)
                    .map(|h| h.origin)
            });
        // Roll the whole arm about the shoulder-to-finger line. The
        // measured string contact and wrist flexion stay fixed. Use the
        // actor's actual shoulder span so either draw side can lead.
        let (upper, elbow, opposite) = if self.side == ArmSide::Left {
            (
                StandardBone::RightUpperArm,
                StandardBone::RightLowerArm,
                StandardBone::LeftUpperArm,
            )
        } else {
            (
                StandardBone::LeftUpperArm,
                StandardBone::LeftLowerArm,
                StandardBone::RightUpperArm,
            )
        };
        if let (Some(at), Some(joint), Some(bend), Some(other)) = (
            hand,
            posed.profile.node(upper),
            posed.profile.node(elbow),
            posed.profile.node(opposite),
        ) {
            let world = |node: usize| {
                posed
                    .placed
                    .transform_point(posed.worlds[node].translation())
            };
            let shoulder = world(joint);
            if let (Some(axis), Some(out), Some(line)) = (
                (at - shoulder).normalized(),
                (shoulder - world(other)).normalized(),
                (self.frame.origin - at).normalized(),
            ) {
                let plane = |v: Vec3| (v - axis * v.dot(axis)).normalized();
                if let (Some(from), Some(to)) = (
                    plane(world(bend) - shoulder),
                    plane(out * 0.70 - line + Vec3::UP * 0.28),
                ) {
                    let angle = axis.dot(from.cross(to)).atan2(from.dot(to));
                    let parent = posed
                        .rig
                        .parent(joint)
                        .map_or(placement, |p| placement * posed.worlds[p].rotation_quat());
                    let swing = Quat::from_axis_angle(
                        parent.inverse().rotate(axis),
                        angle.clamp(-1.58, 1.58) * share * share,
                    );
                    posed.locals[joint].rotation =
                        (swing * posed.locals[joint].rotation).normalized();
                    posed.rig.world_matrices(posed.locals, posed.worlds);
                }
            }
        }
        // A hand socket is free to roll about the draw line. Preserve a
        // little cant while keeping the bow plane readable through release.
        // Do this before sighting so the offset arrow rest is part of the solve.
        if let Some(draw) = hand.and_then(|h| (self.frame.origin - h).normalized())
            && let Some(right) = Vec3::UP.cross(draw).normalized()
        {
            let up = draw.cross(right);
            let upright = Quat::from_basis(right, up, draw);
            self.frame.rotation = self.frame.rotation.slerp(upright, 0.90 * share);
        }
        let string = held_bow_string(self.frame, request.meta, request.scale, hand, true);
        let pivot = posed
            .placed
            .transform_point(posed.worlds[spine].translation());
        // Find the point on the arrow ray as far from the spine as the target.
        // Turning that radius to the target includes the nock's lateral offset.
        let offset = string.nock - pivot;
        let goal = target - pivot;
        let lateral = offset - string.arrow * offset.dot(string.arrow);
        let square = goal.dot(goal) - lateral.dot(lateral);
        if square <= 0. || share <= 0. {
            return;
        }
        let turn = Quat::from_to(lateral + string.arrow * square.sqrt(), goal);
        let swing = Quat::IDENTITY.slerp(turn, share);
        // The gaze was already steered by the animator. Leave it in world space.
        let parent_turn = |node| {
            posed
                .rig
                .parent(node)
                .map_or(placement, |p| placement * posed.worlds[p].rotation_quat())
        };
        if let Some(neck) = posed.profile.node(StandardBone::Neck) {
            let parent = parent_turn(neck);
            let local = &mut posed.locals[neck].rotation;
            *local = (parent.inverse() * swing.inverse() * parent * *local).normalized();
        }
        let parent = parent_turn(spine);
        let local = &mut posed.locals[spine].rotation;
        *local = (parent.inverse() * swing * parent * *local).normalized();
        posed.rig.world_matrices(posed.locals, posed.worlds);
        self.frame.origin = pivot + swing.rotate(self.frame.origin - pivot);
        self.frame.rotation = (swing * self.frame.rotation).normalized();
    }
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn bow_curve(length: f32, girth: [f32; 2]) -> f32 {
    0.42 / (length * girth[1]).max(0.10)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn curve_nocks(resolved: &mut crate::weapons::ResolvedWeapon<'_>) {
    let meta = &mut resolved.meta;
    if meta.class == df_rig::WeaponClass::Bow {
        // Limbs and string anchors use the authored cross-section. The
        // grip must use that same rendered radius, including on a thin bow.
        if let Some([x, z]) = &mut meta.primary_handle_half_m {
            *x *= resolved.girth[0];
            *z *= resolved.girth[1];
        }
        let bend = bow_curve(meta.length_m, resolved.girth);
        for end in [&mut meta.bowstring_top_m, &mut meta.bowstring_bottom_m]
            .into_iter()
            .flatten()
        {
            end[0] *= resolved.girth[0];
            end[2] = (end[2] - bend * end[1] * end[1]) * resolved.girth[1];
        }
    }
}

/// A held bow's string this frame: its ends and where its middle is drawn to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldString {
    pub top: Vec3,
    pub nock: Vec3,
    pub bottom: Vec3,
    /// The way a nocked arrow points: from the nock through the bow's arrow rest.
    pub arrow: Vec3,
    /// Whether the string hand has the string.
    pub drawn: bool,
}

/// The string of the bow `meta` drawn at `frame` and `scale`. While the shot's draw is on
/// (`drawing`) and the string hand `string_hand` is behind the string and within reach of it,
/// the string's middle is in that hand; else the string is straight. Nothing here moves a
/// hand: the draw is the motion's own.
#[must_use]
pub fn held_bow_string(
    frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    string_hand: Option<Vec3>,
    drawing: bool,
) -> HeldString {
    let placed = frame.matrix(scale);
    let at = |local: [f32; 3]| placed.transform_point(Vec3::from_array(local));
    let top = at(meta
        .bowstring_top_m
        .unwrap_or([0.0, meta.length_m * 0.48, -0.15]));
    let bottom = at(meta
        .bowstring_bottom_m
        .unwrap_or([0.0, -meta.length_m * 0.48, -0.15]));
    let rest = at(meta.tip_offset_m);
    let middle = (top + bottom) * 0.5;
    // The string lies behind the rest: the archer's side of the bow.
    let back = (middle - rest).normalized();
    let hand = string_hand.filter(|hand| {
        let pulled = *hand - middle;
        drawing
            && back.is_some_and(|back| pulled.dot(back) > 0.0)
            && pulled.length() < MOST_DRAW_LENGTHS * meta.length_m * scale
    });
    let nock = hand.unwrap_or(middle);
    HeldString {
        top,
        nock,
        bottom,
        arrow: (rest - nock)
            .normalized()
            .unwrap_or_else(|| frame.rotation.rotate(Vec3::new(0.0, 0.0, 1.0))),
        drawn: hand.is_some(),
    }
}
