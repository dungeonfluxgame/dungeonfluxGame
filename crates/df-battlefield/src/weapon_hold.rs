//! The weapons in the hands of a figure its motion machine poses
//! (`planning/battle-models.md`, "The motion engine"; `df_rig::hold`,
//! `planning/battle-weapon-rigging-architecture.md` section 8). The database's moves were built
//! and checked with the rig library's hold, so such a figure is posed with it and with nothing
//! else: machine pose, feet, then here the grip in the measured hand, the weapon pointed as a
//! held weapon is ([`df_rig::WeaponHold::aim`]), the off hand kept on a two-handed weapon's
//! second grip ([`df_rig::steady_off_hand`]) and a shield faced out on its forearm
//! ([`df_rig::ShieldStrap::face_out`]), then the skin. Each weapon is drawn at the frame its
//! hold returns. A figure the manifest's clips pose keeps the page's older arm corrections and
//! socket placement instead; [`crate::animator::Animator::arms_by_hold`] says which.
use df_rig::{
    ArmSide, Convention, HandMeasure, Mat4, OffHandHold, OffHandOutcome, Rig, RigProfile,
    RiggedModel, ShieldStrap, SkinnedMesh, SocketFrame, StandardBone, Transform, Vec3, WeaponClass,
    WeaponHold, WeaponMeta, WeaponSocket,
};

use crate::weapons::WeaponSlotKind;

/// A motion's time step that makes a hold take its aim and its off hand at once: the first
/// frame of a figure's holds.
const HOLD_AT_ONCE_S: f32 = 1.0;
/// Allow the post-action blend to settle before filtering an idle.
const REST_BLEND_MS: f64 = 180.;
/// The farthest a bow's string is drawn back from its rest, in bow lengths: a string hand
/// farther off is not on the string.
const MOST_DRAW_LENGTHS: f32 = 0.6;
/// The steps a hand's closing is told in: the skin is written again only when the fingers
/// have moved by one.
const CLOSING_STEPS: f32 = 50.0;

/// A model's two hands as measured from its skin, at the size it is drawn: measured once per
/// character, read by every figure of it.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureHands {
    right: Option<HandMeasure>,
    left: Option<HandMeasure>,
}

/// Centre of the curl around the string, measured in the same hand frame
/// as the deformed finger vertices. Recompute after the final torso turn.
#[cfg(any(target_arch = "wasm32", test))]
const STRING_RADIUS: f32 = 0.003;

impl FigureHands {
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn string_point(
        &self,
        side: ArmSide,
        profile: &RigProfile,
        worlds: &[Mat4],
        placed: &Mat4,
    ) -> Option<Vec3> {
        let hand = self.of(side)?;
        let local = hand.handle_middle_m(STRING_RADIUS) * (1. / hand.bone_unit_m());
        let bone = worlds.get(profile.node(hand_bone(side))?)?;
        Some(placed.transform_point(bone.transform_point(local)))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn draw_fingers(closing: &mut [Option<HandClosing>; 2], side: ArmSide) {
        let index = usize::from(side == ArmSide::Left);
        closing[index] = Some(HandClosing {
            radius_m: STRING_RADIUS,
            amount: 0.86,
        });
    }

    /// Measures both hands of `model` (after its skin repair), whose bones `profile` and
    /// `convention` name, drawn at `rig_unit_m` metres a rig unit. A mitten or
    /// sparse hand can still take a rigid grip from its own skeleton.
    #[must_use]
    pub fn measure(
        model: &RiggedModel,
        profile: &RigProfile,
        convention: &Convention,
        rig_unit_m: f32,
    ) -> Self {
        let hand = |side| {
            HandMeasure::new(model, profile, convention, side, rig_unit_m)
                .ok()
                .or_else(|| HandMeasure::from_skeleton(&model.rig, profile, side, rig_unit_m))
        };
        Self {
            right: hand(ArmSide::Right),
            left: hand(ArmSide::Left),
        }
    }

    /// The measured hand of `side`, if it could be measured.
    #[must_use]
    pub fn of(&self, side: ArmSide) -> Option<&HandMeasure> {
        match side {
            ArmSide::Right => self.right.as_ref(),
            ArmSide::Left => self.left.as_ref(),
        }
    }

    /// Fit a fresh manifest instance, never the shared asset. A stowed
    /// item keeps the dimensions of its inventory hand across transfers,
    /// ragdolls, drops and the creator preview.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn fit_mesh(
        &self,
        weapon: &mut crate::weapons::ResolvedWeapon<'_>,
        height_m: f32,
        slot: WeaponSlotKind,
        socket: WeaponSocket,
    ) {
        if matches!(weapon.meta.class, WeaponClass::Shield | WeaponClass::Bow) {
            return;
        }
        let left = match socket {
            WeaponSocket::LeftHand => true,
            WeaponSocket::RightHand => false,
            _ => {
                slot == WeaponSlotKind::OffHand
                    || (slot == WeaponSlotKind::Focus
                        && crate::weapons::srd_weapon_spec(&weapon.meta.id)
                            .is_some_and(|s| s.offhand_focus))
            }
        };
        let side = if left { ArmSide::Left } else { ArmSide::Right };
        if let Some(hand) = self.of(side) {
            let scale = weapon.drawn_scale(height_m);
            if let Ok((girth, _)) = WeaponHold::handle_fit(hand, &weapon.meta, scale, height_m) {
                weapon.girth = [girth; 2];
            }
        }
    }
}

/// Guide the last part of the motion along the authored cut. A fixed
/// chest target makes every cut converge on a straight jab for several
/// frames. Use a near-side contact, with sweep scaled to both bodies.
#[cfg(any(target_arch = "wasm32", test))]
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

fn other(side: ArmSide) -> ArmSide {
    match side {
        ArmSide::Right => ArmSide::Left,
        ArmSide::Left => ArmSide::Right,
    }
}

/// A bare-hand loop has no grip spacing. Set the shoulders before
/// measuring reach, then use the same palm targets as a carried staff.
#[cfg(any(target_arch = "wasm32", test))]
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
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn guide_short_arm(ik: &mut PosedRig<'_>, side: ArmSide, point: Vec3) {
    use StandardBone::*;
    use df_rig::Quat;
    let (arm, elbow, other) = match side {
        ArmSide::Right => (RightUpperArm, RightLowerArm, LeftUpperArm),
        ArmSide::Left => (LeftUpperArm, LeftLowerArm, RightUpperArm),
    };
    let joint = |bone| ik.profile.node(bone);
    let (Some(a), Some(e), Some(o), Some(h), Some(inv)) = (
        joint(arm),
        joint(elbow),
        joint(other),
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

/// One weapon a figure has in hand this frame, as the loadout places it.
#[derive(Debug, Clone, Copy)]
pub struct HoldRequest<'a> {
    /// The loadout slot it is drawn for.
    pub slot: WeaponSlotKind,
    pub weapon_id: &'a str,
    pub meta: &'a WeaponMeta,
    /// The scale it is drawn at along its length.
    pub scale: f32,
    /// Where the loadout puts it: a hand, or the forearm for a shield. Any other socket is
    /// not held.
    pub socket: WeaponSocket,
    /// Whether the other hand takes its second grip (or a crossbow's stock).
    pub both_hands: bool,
}

/// How one weapon is held: in a hand, or strapped to a forearm.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    InHand {
        hold: WeaponHold,
        off: Option<OffHandHold>,
    },
    Strapped(ShieldStrap),
}

/// One held weapon, kept across frames.
#[derive(Debug, Clone, PartialEq)]
struct HeldItem {
    slot: WeaponSlotKind,
    weapon_id: String,
    socket: WeaponSocket,
    scale: f32,
    both_hands: bool,
    held: Held,
    wrists: df_rig::GripWrists,
    primary_shift_m: f32,
}

impl HeldItem {
    /// Takes `request`'s weapon into the hand, or onto the forearm, its socket names. `None`
    /// when that hand was not measured, the hold cannot be fitted, or the thing has no handle
    /// to hold it by (a shield-class item carried in a hand, such as a book).
    fn take(hands: &FigureHands, request: &HoldRequest<'_>, height_m: f32) -> Option<Self> {
        let mut primary_shift_m = 0.;
        let held = match request.socket {
            WeaponSocket::RightHand | WeaponSocket::LeftHand
                if request.meta.class != WeaponClass::Shield =>
            {
                let side = if request.socket == WeaponSocket::RightHand {
                    ArmSide::Right
                } else {
                    ArmSide::Left
                };
                let main = hands.of(side)?;
                let support = hands.of(other(side)).filter(|_| request.both_hands);
                let class = crate::weapons::grip_class(request.meta.class, request.both_hands);
                // A versatile mesh is baked for one palm. Reserve half a hand
                // at the end and prefer the rear grip used by two-hand takes.
                // Only spend the measured handle run, never reach onto a blade.
                let mut fitted;
                let meta = if class != request.meta.class
                    && let Some(hand) = support
                {
                    fitted = request.meta.clone();
                    fitted.class = class;
                    if fitted.secondary_grip_m.is_none()
                        && let Some([rear, front]) = fitted.handle_run_m
                        && let Some(wanted) = class.default_secondary_grip_m()
                    {
                        // A short grip can be held with the little fingers
                        // tucked in. Keep both palm centres on the measured run.
                        let half = |hand: &HandMeasure| {
                            0.18 * hand.length_m().clamp(0.09 * height_m, 0.13 * height_m)
                                / request.scale
                        };
                        let margin = half(hand);
                        let apart = half(main) + margin;
                        // Keep the same palm order as the take. When
                        // the rear is too short, slide the lead palm
                        // forward instead of crossing the two wrists.
                        let back = rear - margin;
                        let slide = (apart - back).max(0.);
                        if slide <= (front - half(main)).max(0.) {
                            primary_shift_m = slide * request.scale;
                            fitted.secondary_grip_m =
                                Some(-(back + slide).min(wanted.abs().max(apart)));
                        }
                    }
                    &fitted
                } else {
                    request.meta
                };
                // A heavy head with a long rear shaft can drive the end
                // through the torso. Move the pair back together, keeping
                // the support hand inside the measured handle run.
                if class == WeaponClass::TwoHandedHafted
                    && support.is_some()
                    && let (Some([back, _]), Some(secondary)) =
                        (meta.handle_run_m, meta.secondary_grip_m)
                    && secondary < 0.
                    && primary_shift_m == 0.
                {
                    let margin = height_m * 0.033 / request.scale;
                    let excess = meta.length_m * 0.55 - meta.tip_offset_m[1];
                    primary_shift_m =
                        -excess.max(0.).min((back + secondary - margin).max(0.)) * request.scale;
                }
                let hold = WeaponHold::new(main, meta, request.scale, height_m).ok()?;
                let off = support.and_then(|hand| OffHandHold::new(&hold, hand, meta, None));
                Held::InHand { hold, off }
            }
            WeaponSocket::LeftForearm if request.meta.class == WeaponClass::Shield => {
                Held::Strapped(ShieldStrap::new(hands.of(ArmSide::Left)?, request.scale).ok()?)
            }
            _ => return None,
        };
        Some(Self {
            slot: request.slot,
            weapon_id: request.weapon_id.to_owned(),
            socket: request.socket,
            scale: request.scale,
            both_hands: request.both_hands,
            held,
            wrists: df_rig::GripWrists::default(),
            primary_shift_m,
        })
    }

    /// Whether this is still the hold `request` asks for: if not, what is in the hand
    /// changed and the hold is made again.
    fn is(&self, request: &HoldRequest<'_>) -> bool {
        self.slot == request.slot
            && self.weapon_id == request.weapon_id
            && self.socket == request.socket
            && self.scale == request.scale
            && self.both_hands == request.both_hands
    }
}

/// A weapon as one frame's hold places it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldPose {
    /// The loadout slot of the weapon.
    pub slot: WeaponSlotKind,
    /// The weapon's rigid frame in the world: its grip and its turn.
    pub frame: SocketFrame,
    /// How much thinner than its file the weapon is drawn across its handle so the handle
    /// fits the hand; `None` for a weapon that keeps its mesh's own girth (a bow, whose limbs
    /// and string ends are shaped at that girth, and a shield).
    pub girth: Option<f32>,
    /// The hand that holds it (a shield's is its arm's).
    pub side: ArmSide,
    /// The radius the hand's fingers close on, in metres.
    pub closing_radius_m: f32,
    /// How far the hold turned the weapon from the motion's wrist, in radians.
    pub aimed_rad: f32,
    /// What the off hand did, for a weapon of two hands.
    pub off_hand: Option<OffHandOutcome>,
    /// The radius the off hand's fingers close on, when it closes on a second grip.
    pub off_closing_radius_m: Option<f32>,
    /// Centres of the curls in right and left hand bone space.
    pub(crate) haft_pivots: Option<[Vec3; 2]>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy)]
struct Swing {
    goal: df_rig::Quat,
    blend: f32,
    clear: f32,
    lock_contact: f32,
}

// Keep the clearance pass through the low hold after a charge.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) const HAFT_RECOVERY_S: f32 = 0.78;

/// Axial and radial limits of the actual mesh before character scaling.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy)]
pub(crate) struct HaftBounds {
    rear: f32,
    front: f32,
    radial: f32,
}

#[cfg(any(target_arch = "wasm32", test))]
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

/// A rig as posed this frame: the buffers a hold reads and rewrites.
pub struct PosedRig<'a> {
    pub rig: &'a Rig,
    pub profile: &'a RigProfile,
    /// The posed local transforms, in rig space.
    pub locals: &'a mut [Transform],
    /// The posed world matrices of `locals` (`Rig::world_matrices`), in rig space.
    pub worlds: &'a mut Vec<Mat4>,
    /// Rig space to the world, in metres.
    pub placed: &'a Mat4,
}

#[cfg(any(target_arch = "wasm32", test))]
impl PosedRig<'_> {
    /// Open the shoulder line before either arm is solved. A square-on take
    /// leaves the wrist unreachable and the grip retracts just before release.
    /// Use the current rig's own shoulders. Keep the gaze and feet planted.
    pub(crate) fn present_draw(&mut self, side: ArmSide, target: Vec3, share: f32) {
        use df_rig::Quat;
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

/// One figure's holds of what it has in hand, kept across frames: a hold remembers where its
/// weapon pointed and how much of the off hand's grip is applied, so it is made when the
/// weapon is taken and made again only when what is in that hand changes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FigureHolds {
    items: Vec<HeldItem>,
    /// When the holds last posed the figure, on the play clock.
    posed_ms: Option<f64>,
    pub(crate) carry: (f32, f32),
    pub(crate) guard: f32,
    pub(crate) resting: bool,
    rest_since_ms: Option<f64>,
}

impl FigureHolds {
    /// The creator's unarmed loops have no lead hand. For a long
    /// rear grip place the dominant palm at the rear, the support at the
    /// original centre. Both contacts stay on the measured handle run.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn preview_pose(
        &mut self,
        hands: &FigureHands,
        request: HoldRequest<'_>,
        height_m: f32,
        posed: &mut PosedRig<'_>,
        now_ms: f64,
    ) -> Vec<HeldPose> {
        if request.both_hands
            && request.meta.class == WeaponClass::Polearm
            && let Some(rear) = request.meta.secondary_grip_m.filter(|x| *x < 0.)
            && request.meta.handle_run_m.is_some_and(|run| run[0] >= -rear)
        {
            let mut meta = request.meta.clone();
            meta.secondary_grip_m = Some(-rear);
            meta.handle_run_m = meta.handle_run_m.map(|[a, b]| [a + rear, b - rear]);
            std::mem::swap(
                &mut meta.primary_handle_half_m,
                &mut meta.secondary_handle_half_m,
            );
            let mut result = self.pose(
                hands,
                &[HoldRequest {
                    meta: &meta,
                    ..request
                }],
                height_m,
                posed,
                now_ms,
            );
            for prop in &mut result {
                prop.frame.origin =
                    prop.frame.origin - prop.frame.basis().1 * (rear * request.scale);
            }
            return result;
        }
        self.pose(hands, &[request], height_m, posed, now_ms)
    }

    /// Holds `wanted` (the weapons a figure `height_m` tall has in hand this frame, the one in
    /// both hands first) on the pose just set, at `now_ms` on the play clock. Holds kept from
    /// the last frame go on; new ones are made, and those of weapons no longer in hand are
    /// dropped. Each weapon is pointed ([`WeaponHold::aim`]), then its off hand kept on it
    /// ([`df_rig::GripWrists::fit`]), and a shield faced out, rewriting the arms in `posed`.
    /// Returns the placement of each held item. Items without a measured hand
    /// retain their original placement.
    ///
    /// Call it after the feet are planted and before the joint matrices are made.
    pub fn pose(
        &mut self,
        hands: &FigureHands,
        wanted: &[HoldRequest<'_>],
        height_m: f32,
        posed: &mut PosedRig<'_>,
        now_ms: f64,
    ) -> Vec<HeldPose> {
        let mut kept = std::mem::take(&mut self.items);
        for request in wanted {
            let item = match kept.iter().position(|item| item.is(request)) {
                Some(index) => Some(kept.swap_remove(index)),
                None => HeldItem::take(hands, request, height_m),
            };
            self.items.extend(item);
        }
        let dt_s = self.posed_ms.map_or(HOLD_AT_ONCE_S, |posed_ms| {
            ((now_ms - posed_ms) / 1000.0) as f32
        });
        self.posed_ms = Some(now_ms);
        // Idle can begin while the outgoing action is still blending away.
        // Follow that performance before damping the quiet hold.
        if !self.resting || !(0. ..0.18).contains(&dt_s) || !kept.is_empty() {
            self.rest_since_ms = None;
        }
        let settled =
            self.resting && now_ms - *self.rest_since_ms.get_or_insert(now_ms) >= REST_BLEND_MS;
        let PosedRig {
            rig,
            profile,
            locals,
            worlds,
            placed,
        } = posed;
        let paired = wanted.iter().any(|p| p.meta.class == WeaponClass::Shield);
        let mut outcomes = Vec::with_capacity(self.items.len());
        for item in &mut self.items {
            outcomes.push(match &mut item.held {
                Held::InHand { hold, off } => {
                    let aimed_rad =
                        hold.aim(rig, profile, locals, worlds, placed, off.as_mut(), dt_s);
                    if self.carry.0 > 0.001
                        && hold.class == WeaponClass::Staff
                        && let Some(hand) = off.as_mut()
                    {
                        df_rig::GripWrists::staff_carry_grip(hand);
                    }
                    item.wrists.guard = self.guard;
                    item.wrists.resting = settled;
                    let outcome = item.wrists.fit(
                        rig,
                        profile,
                        locals,
                        worlds,
                        placed,
                        hold,
                        off.as_mut(),
                        dt_s,
                    );
                    if (matches!(hold.class, WeaponClass::Staff | WeaponClass::Polearm)
                        && off.is_some())
                        || (paired && hold.class == WeaponClass::OneHandedBlade)
                    {
                        item.wrists.carry(
                            &mut df_rig::IkPose {
                                rig,
                                profile,
                                locals,
                                worlds,
                                placed: **placed,
                            },
                            hold,
                            off.as_ref(),
                            self.carry.0,
                            self.carry.1,
                        );
                    }
                    (aimed_rad, outcome)
                }
                Held::Strapped(strap) => (strap.face_out(profile, worlds, placed, dt_s), None),
            });
        }
        // Read after every hold: a weapon hand is aimed and may have given way to its off hand.
        self.items
            .iter()
            .zip(outcomes)
            .filter_map(|(item, (aimed_rad, off_hand))| {
                let world_of = |bone| profile.node(bone).and_then(|node| worlds.get(node));
                Some(match &item.held {
                    Held::InHand { hold, off } => HeldPose {
                        slot: item.slot,
                        frame: {
                            let mut frame = hold.frame(world_of(hand_bone(hold.side))?, placed);
                            frame.origin = frame.origin - frame.basis().1 * item.primary_shift_m;
                            frame
                        },
                        girth: (hold.class != WeaponClass::Bow).then_some(hold.girth),
                        side: hold.side,
                        closing_radius_m: hold.handle_radius_m,
                        haft_pivots: if hold.class == WeaponClass::TwoHandedHafted {
                            off.as_ref().and_then(|support| {
                                let pivot = |side, radius| {
                                    let hand = hands.of(side)?;
                                    Some(hand.handle_middle_m(radius) * (1. / hand.bone_unit_m()))
                                };
                                let a = pivot(hold.side, hold.handle_radius_m)?;
                                let b = pivot(other(hold.side), support.closing_radius_m()?)?;
                                Some(if hold.side == ArmSide::Right {
                                    [a, b]
                                } else {
                                    [b, a]
                                })
                            })
                        } else {
                            None
                        },
                        aimed_rad,
                        off_hand,
                        off_closing_radius_m: off.as_ref().and_then(OffHandHold::closing_radius_m),
                    },
                    Held::Strapped(strap) => {
                        let forearm = world_of(forearm_bone(strap.side))?;
                        let turn = placed.rotation_quat() * forearm.rotation_quat();
                        HeldPose {
                            slot: item.slot,
                            frame: SocketFrame {
                                origin: placed.transform_point(
                                    forearm.transform_point(strap.on_forearm.translation),
                                ),
                                rotation: (turn * strap.on_forearm.rotation).normalized(),
                            },
                            girth: None,
                            side: strap.side,
                            closing_radius_m: strap.bar_radius_m,
                            haft_pivots: None,
                            aimed_rad,
                            off_hand,
                            off_closing_radius_m: None,
                        }
                    }
                })
            })
            .collect()
    }

    /// Whether the figure holds nothing by a hold.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// How one hand's fingers are closed: on a handle of `radius_m`, `amount` of the way (0 open
/// as the model has them, 1 closed), in steps of a fiftieth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandClosing {
    pub radius_m: f32,
    pub amount: f32,
}

/// How the fingers of the right hand, then of the left, are closed on what `held` has them
/// hold: a weapon hand wholly on its handle, an off hand as far as its hold is on its grip
/// ([`OffHandOutcome::closed_share`]), a shield arm's fist on the grip bar. `None` for a hand
/// that holds nothing, or lies open under a crossbow's stock.
#[must_use]
pub fn finger_closing(held: &[HeldPose]) -> [Option<HandClosing>; 2] {
    let mut closing = [None; 2];
    let slot = |side| match side {
        ArmSide::Right => 0,
        ArmSide::Left => 1,
    };
    for pose in held {
        closing[slot(pose.side)] = Some(HandClosing {
            radius_m: pose.closing_radius_m,
            amount: 1.0,
        });
        if let (Some(off), Some(radius_m)) = (pose.off_hand, pose.off_closing_radius_m) {
            let amount = (off.closed_share * CLOSING_STEPS).round() / CLOSING_STEPS;
            closing[slot(other(pose.side))] =
                (amount > 0.0).then_some(HandClosing { radius_m, amount });
        }
    }
    closing
}

/// A model's bind-pose skin with fingers closed: every vertex's place and normal, in the
/// mesh's own order.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedSkin {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
}

/// `mesh`'s positions and normals with the fingers of `hands` closed as `closing` says (the
/// right hand's, then the left's): a figure's own copy of its model's skin while it holds
/// something, the model's being shared by every figure of it. `None` when no finger moves.
#[must_use]
pub fn closed_skin(
    mesh: &SkinnedMesh,
    hands: &FigureHands,
    closing: &[Option<HandClosing>; 2],
) -> Option<ClosedSkin> {
    let mut skin: Option<ClosedSkin> = None;
    for (side, closing) in [ArmSide::Right, ArmSide::Left].into_iter().zip(closing) {
        let Some(closing) = closing else { continue };
        let Some(closed) = hands
            .of(side)
            .filter(|hand| hand.finger_places() > 0)
            .and_then(|hand| hand.close(closing.radius_m).ok())
        else {
            continue;
        };
        let skin = skin.get_or_insert_with(|| ClosedSkin {
            positions: mesh.positions.clone(),
            normals: mesh.normals.clone(),
        });
        for vertex in &closed.vertices {
            let index = vertex.index as usize;
            if let (Some(position), Some(normal)) =
                (skin.positions.get_mut(index), skin.normals.get_mut(index))
            {
                (*position, *normal) = vertex.at(closing.amount);
            }
        }
    }
    skin
}

fn hand_bone(side: ArmSide) -> StandardBone {
    match side {
        ArmSide::Right => StandardBone::RightHand,
        ArmSide::Left => StandardBone::LeftHand,
    }
}

fn forearm_bone(side: ArmSide) -> StandardBone {
    match side {
        ArmSide::Right => StandardBone::RightLowerArm,
        ArmSide::Left => StandardBone::LeftLowerArm,
    }
}

impl HeldPose {
    /// A bowstring, a strapped shield and a second grip each have
    /// their own constraints. Only relax a genuinely unused wrist.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn free_hand(held: &[Self]) -> Option<ArmSide> {
        let [item] = held else { return None };
        (item.girth.is_some() && item.off_hand.is_none()).then(|| other(item.side))
    }

    /// Main and supporting curl centres after skinning transforms.
    #[cfg(any(target_arch = "wasm32", test))]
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
    #[cfg(any(target_arch = "wasm32", test))]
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
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn stage_contact(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
    ) {
        Self::stage_point(held, posed, request, target, weight, 1.);
    }

    /// Meet the near surface on the action clock. Continue down past
    /// contact instead of parking the tip on the defender during recoil.
    /// This pass is only for a confirmed two-hand cut. A miss keeps
    /// the authored clearance and a parry keeps its own crossing point.
    #[cfg(any(target_arch = "wasm32", test))]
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
                    let local = df_rig::Quat::from_basis(Vec3::UP.cross(face), Vec3::UP, face);
                    let (sin, cos) = (0.48 - 0.61 * sweep).sin_cos();
                    let axis = near * cos - travel * sin;
                    let leading = normal.cross(axis);
                    let goal = df_rig::Quat::from_basis(normal, axis, leading) * local.inverse();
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
    #[cfg(any(target_arch = "wasm32", test))]
    fn clear_haft(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        bounds: HaftBounds,
        floor: f32,
        near: Vec3,
        free: f32,
    ) {
        use df_rig::Quat;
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

    #[cfg(any(target_arch = "wasm32", test))]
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

    #[cfg(any(target_arch = "wasm32", test))]
    fn stage_point(
        held: &mut [Self],
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
        fraction: f32,
    ) {
        use df_rig::Quat;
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
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn open_guard(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        incoming: Vec3,
        age: f32,
        floor: f32,
    ) {
        use df_rig::Quat;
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
    #[cfg(any(target_arch = "wasm32", test))]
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

    /// Close a reach deficit from the lower spine before solving the
    /// two palms. Preserve the eye line and the planted legs.
    #[cfg(any(target_arch = "wasm32", test))]
    fn lean_into_reach(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
    ) {
        use StandardBone::*;
        use df_rig::Quat;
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
    #[cfg(any(target_arch = "wasm32", test))]
    fn reach_pair(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        target: Vec3,
        weight: f32,
        fraction: f32,
        swing: Option<Swing>,
    ) {
        use df_rig::Quat;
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

    #[cfg(any(target_arch = "wasm32", test))]
    fn pitch_to_contact(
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
        let rotation = df_rig::Quat::from_axis_angle(axis, pitch * weight);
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

    /// Turn both arms together at the spine. The grip, the rest and the
    /// nock stay rigid relative to the torso, and the hips and feet stay put.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn sight_bow(
        &mut self,
        posed: &mut PosedRig<'_>,
        request: &HoldRequest<'_>,
        hands: &FigureHands,
        target: Vec3,
        share: f32,
    ) {
        use df_rig::Quat;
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
