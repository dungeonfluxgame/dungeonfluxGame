//! The other hand on a weapon ([`OffHandHold`], [`steady_off_hand`]). A weapon of two hands
//! (a two-handed blade or haft, a polearm, a staff) has the off hand closed on its second
//! grip. Each frame, once the weapon is aimed ([`WeaponHold::aim`]), the off hand is turned so
//! its grip lies along the shaft and its arm is bent to carry it there. Where the grip lies
//! past the off arm's reach the weapon hand gives way toward the off shoulder, carrying the
//! weapon, by just the shortfall; the off hand lets go only of a grip behind the body, or one
//! the weapon hand would have to give way too far to share, and it takes and leaves its grip
//! over time, opening as it goes. A crossbow's stock rests on the open off palm, and only
//! while the pose brings it within that arm's reach.
mod wrist;
pub use wrist::GripWrists;

use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::profile::RigProfile;
use crate::rig::{Rig, RigidMesh};
use crate::skeleton::StandardBone;
use crate::socket::{REFERENCE_HEIGHT_M, SocketFrame};
use crate::solver::{
    ArmSide, TwoBoneChain, TwoBonePass, apply_analytic_two_bone_pass, arm_bones,
    recompute_subtree_worlds,
};
use crate::weapon::{WeaponClass, WeaponMeta};

use super::measure::HandMeasure;
use super::{WeaponHold, eased};

/// The share of its straight arm the off hand reaches its grip with at most.
const OFF_HAND_REACH_SHARE: f32 = 0.97;
/// The share of its own arm the weapon hand gives way by at most before the off hand starts to
/// let go; a staff's, which is as often carried in one hand; and how much further, as a share
/// of that arm, before the off hand is off wholly.
const WEAPON_HAND_GIVES_SHARE: f32 = 0.45;
const STAFF_HAND_GIVES_SHARE: f32 = 0.15;
/// With an unbroken shaft the rear hand can follow a sliding grip back across
/// the body, from an extended arm toward its shoulder.
const LONG_SHAFT_GIVES_SHARE: f32 = 0.95;
const WEAPON_HAND_LETS_GO_MORE: f32 = 0.35;
/// The motion's two hands say where the weapon points from this share of the grips' spacing
/// apart, wholly from the second; and only while their line is within the first angle of
/// where it points without them, fading to nothing over the second, in radians (a generated
/// motion's hands often lie across the weapon they are meant to hold).
const AIM_FROM_APART: f32 = 0.5;
const AIM_WHOLE_APART: f32 = 0.9;
const HANDS_MOST_OFF_RAD: f32 = 0.8;
const HANDS_FADE_RAD: f32 = 0.5;
/// How much nearer the other side of the weapon hand has to be for a staff's off hand to
/// change sides, in metres on a figure of the reference height.
const STAFF_SIDE_NEARER_M: f32 = 0.1;
/// How fast the off hand takes or leaves its grip, in shares a second of the motion's time.
const OFF_HAND_SHARES_PER_S: f32 = 5.0;
/// The weight at which the off hand's fingers are closed wholly.
const CLOSED_AT_WEIGHT: f32 = 0.7;
/// How far behind the chest (metres on a figure of the reference height) a grip may lie before
/// reaching it would twist the arm behind the back, and how much further before the hand lets
/// go.
const OFF_HAND_BEHIND_CHEST_M: f32 = 0.05;
const OFF_HAND_BEHIND_LETS_GO_M: f32 = 0.2;
/// The share of the off arm a crossbow's stock may lie past its reach before the resting hand
/// leaves it wholly.
const RESTING_LETS_GO_SHARE: f32 = 0.25;
/// The most of its straight length an arm is stretched to.
const ARM_MOST_REACH_SHARE: f32 = 0.995;
/// The least the weapon hand gives way by, in metres; less is not worth a solve.
const LEAST_GIVE_M: f32 = 1e-4;
/// How far behind the knuckles a crossbow's stock rests on the palm, in hand lengths.
const REST_BEHIND_KNUCKLES_SHARE: f32 = 0.2;
/// The stretch of a crossbow's stock about its second grip, and to either side of the bolt's
/// line, whose underside the palm rests against, in metres at weapon scale 1.
const STOCK_ALONG_M: f32 = 0.03;
const STOCK_ASIDE_M: f32 = 0.04;

/// How the off hand is on the weapon, in the off hand bone's frame.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OffHandGrip {
    /// Closed on the second grip, its grip line (toward the thumb) along the shaft. The weapon
    /// hand gives way by `gives_share` of its arm at most; with `either_side` the grip is
    /// taken on whichever side of the weapon hand lies nearer (a staff).
    Closed {
        grip_axis: Vec3,
        gives_share: f32,
        either_side: bool,
    },
    /// Open under a crossbow's stock, which hangs `drop_m` below the bolt's line there.
    Resting {
        palm: Vec3,
        fingers: Vec3,
        drop_m: f32,
    },
}

/// The off hand readied for a held weapon (see the module): made when the weapon is taken,
/// then passed to [`WeaponHold::aim`] and [`steady_off_hand`] each frame, which keep in it
/// how much of the hold is applied and, for a staff, which side of the weapon hand is gripped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffHandHold {
    side: ArmSide,
    /// The weapon in its own hand.
    weapon: WeaponHold,
    grip: OffHandGrip,
    /// The point of the hand that goes on the weapon, in the hand bone's frame and units.
    hold_point: Vec3,
    /// The second grip along the weapon from its first, in metres as drawn (signed).
    along_m: f32,
    /// The wielder's height against the reference height.
    stature: f32,
    closing_radius_m: Option<f32>,
    /// 1 with the second grip on the side the weapon's record has it, -1 on the other.
    grip_side: f32,
    /// A measured length of uninterrupted shaft lets this hand slide toward the
    /// other. Never cross the palms or change sides during a firm grasp.
    slide_limit_m: f32,
    slide_m: Option<f32>,
    /// The weight applied on the last frame; `None` before the first.
    shown: Option<f32>,
}

/// What [`steady_off_hand`] did on one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffHandOutcome {
    /// How much of the hold it applied: 1 with the off hand on its grip, 0 with the off arm
    /// left as the pose has it.
    pub weight: f32,
    /// How far the off hand's fingers are to be closed ([`crate::ClosedHand::apply_amount`]):
    /// wholly from a weight of 0.7, open at 0. Always 0 for a hand resting under a crossbow.
    pub closed_share: f32,
    /// How far the off hand's hold point was from its grip in the pose, in world metres.
    pub grip_gap_m: f32,
    /// How far the off wrist has to be from its shoulder to take the grip, as a share of the
    /// arm's straight length.
    pub reach_share: f32,
    /// How far behind the chest the grip lies, in the trunk's own frame, less how far it lies
    /// above the shoulders, in metres on a figure of the reference height (negative in front).
    pub behind_chest_m: f32,
    /// How far the weapon hand gave way toward the off shoulder, in world metres.
    pub weapon_hand_gave_m: f32,
}

impl OffHandOutcome {
    const UNTOUCHED: Self = Self {
        weight: 0.0,
        closed_share: 0.0,
        grip_gap_m: 0.0,
        reach_share: 0.0,
        behind_chest_m: 0.0,
        weapon_hand_gave_m: 0.0,
    };
}

pub(super) fn other(side: ArmSide) -> ArmSide {
    match side {
        ArmSide::Left => ArmSide::Right,
        ArmSide::Right => ArmSide::Left,
    }
}

/// How far a crossbow's stock hangs below the bolt's line at its second grip, in metres at
/// weapon scale 1: read from its mesh, else half the stock's thickness there from its record.
fn stock_drop_m(stock: Option<&RigidMesh>, meta: &WeaponMeta, along_m: f32) -> f32 {
    let Some(stock) = stock else {
        return meta
            .secondary_handle_half_m
            .map_or(0.0, |[_, half_y]| half_y.max(0.0));
    };
    stock
        .positions
        .iter()
        .filter(|[x, _, z]| (z - along_m).abs() < STOCK_ALONG_M && x.abs() < STOCK_ASIDE_M)
        .fold(0.0, |drop_m, [_, y, _]| drop_m.max(-y))
}

impl OffHandHold {
    /// Readies `off_hand` (the hand opposite `hold`'s) for the weapon `meta` describes. A
    /// weapon gripped in both hands ([`WeaponClass::default_secondary_grip_m`] without
    /// [`WeaponClass::clamp_offhand_ik`]) closes the hand on its second grip: the handle's own
    /// half thickness there ([`WeaponMeta::secondary_handle_half_m`]) at the weapon's size and
    /// girth, else the first grip's radius. A crossbow rests on the open palm; `weapon` is its
    /// mesh in its own metres, read for how far the stock hangs below the bolt's line (without
    /// it, half the stock's recorded thickness). `None` for a weapon of one hand, one without
    /// a second grip, or an `off_hand` on `hold`'s own side.
    #[must_use]
    pub fn new(
        hold: &WeaponHold,
        off_hand: &HandMeasure,
        meta: &WeaponMeta,
        weapon: Option<&RigidMesh>,
    ) -> Option<Self> {
        let along_m = meta
            .secondary_grip_m
            .filter(|along_m| along_m.is_finite() && *along_m != 0.0)?;
        if meta.class.default_secondary_grip_m().is_none() || off_hand.side == hold.side {
            return None;
        }
        let continuous = matches!(meta.class, WeaponClass::Staff | WeaponClass::Polearm)
            && meta
                .handle_run_m
                .is_some_and(|run| run[usize::from(along_m > 0.)] >= along_m.abs());
        let slide_limit_m = if continuous {
            (along_m.abs() * hold.size - 0.8 * off_hand.length_m).max(0.)
        } else if meta.class == WeaponClass::TwoHandedHafted && hold.wielder_height_m > 2.0 {
            (along_m.abs() * hold.size * 0.45).max(0.)
        } else {
            0.
        };
        let to_bone_units = 1.0 / off_hand.bone_unit_m;
        let readied = |grip: OffHandGrip, hold_point_m: Vec3, closing_radius_m: Option<f32>| Self {
            side: off_hand.side,
            weapon: *hold,
            grip,
            hold_point: hold_point_m * to_bone_units,
            along_m: along_m * hold.size,
            stature: hold.wielder_height_m / REFERENCE_HEIGHT_M,
            closing_radius_m,
            grip_side: 1.0,
            shown: None,
            slide_limit_m,
            slide_m: None,
        };
        if meta.class.clamp_offhand_ik() {
            let hold_point = off_hand.line.middle[0]
                - off_hand.knuckle_heading() * (REST_BEHIND_KNUCKLES_SHARE * off_hand.length_m)
                + off_hand.palm * (off_hand.finger_thickness_m / 2.0);
            let grip = OffHandGrip::Resting {
                palm: off_hand.palm,
                fingers: off_hand.knuckle_heading(),
                drop_m: stock_drop_m(weapon, meta, along_m) * hold.size,
            };
            return Some(readied(grip, hold_point, None));
        }
        // The handle may be thicker or thinner at the second grip; it keeps the first's girth.
        let radius_m = meta
            .secondary_handle_half_m
            .filter(|halves| halves.iter().all(|half| half.is_finite() && *half > 0.0))
            .map_or(hold.handle_radius_m, |[half_x, half_z]| {
                (half_x + half_z) / 2.0 * hold.size * hold.girth
            });
        let is_staff = meta.class == WeaponClass::Staff;
        let grip = OffHandGrip::Closed {
            grip_axis: off_hand.grip_axis(),
            gives_share: if continuous {
                LONG_SHAFT_GIVES_SHARE
            } else if is_staff {
                STAFF_HAND_GIVES_SHARE
            } else {
                WEAPON_HAND_GIVES_SHARE
            },
            either_side: is_staff,
        };
        Some(readied(
            grip,
            off_hand.handle_middle_m(radius_m),
            Some(radius_m),
        ))
    }

    /// Which hand it is.
    #[must_use]
    pub fn side(&self) -> ArmSide {
        self.side
    }

    /// The radius the off hand's fingers close on ([`HandMeasure::close`]), in metres; `None`
    /// for a hand that stays open under a crossbow's stock.
    #[must_use]
    pub fn closing_radius_m(&self) -> Option<f32> {
        self.closing_radius_m
    }
}

/// 1 while `value` is at most `full`, 0 from `none`, eased between.
fn fading(value: f32, full: f32, none: f32) -> f32 {
    smooth((none - value) / (none - full))
}

/// 0 while `value` is at most `none`, 1 from `full`, eased between.
pub(super) fn rising(value: f32, none: f32, full: f32) -> f32 {
    smooth((value - none) / (full - none))
}

/// `share` held within 0 and 1 and eased at both ends.
fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// The turn taking `along` onto `to_along` and `up` onto `to_up` (each pair square).
fn frame_turn(along: Vec3, up: Vec3, to_along: Vec3, to_up: Vec3) -> Quat {
    let frame = |along: Vec3, up: Vec3| Quat::from_basis(along, up, along.cross(up));
    frame(to_along, to_up) * frame(along, up).inverse()
}

/// One arm's nodes and joints in the world.
#[derive(Clone, Copy)]
pub(super) struct Arm {
    chain: TwoBoneChain,
    pub(super) shoulder: Vec3,
    pub(super) hand_at: Vec3,
    /// Its straight length, in world metres.
    pub(super) length_m: f32,
}

/// A posed rig and where its figure stands.
pub(super) struct Posed<'a> {
    rig: &'a Rig,
    profile: &'a RigProfile,
    locals: &'a mut [Transform],
    worlds: &'a mut [Mat4],
    placed: &'a Mat4,
    /// World to rig space, and the figure's turn.
    unplaced: Mat4,
    turn: Quat,
}

impl<'a> Posed<'a> {
    /// `None` when `placed` flattens space.
    pub(super) fn new(
        rig: &'a Rig,
        profile: &'a RigProfile,
        locals: &'a mut [Transform],
        worlds: &'a mut [Mat4],
        placed: &'a Mat4,
    ) -> Option<Self> {
        Some(Self {
            rig,
            profile,
            locals,
            worlds,
            placed,
            unplaced: placed.inverse_affine()?,
            turn: placed.rotation_quat(),
        })
    }
}

impl Posed<'_> {
    fn at(&self, node: usize) -> Vec3 {
        self.placed.transform_point(self.worlds[node].translation())
    }

    /// Where `bone` is in the world; `None` when the rig or the buffers lack it.
    pub(super) fn bone_at(&self, bone: StandardBone) -> Option<Vec3> {
        let node = self.profile.node(bone)?;
        (node < self.worlds.len()).then(|| self.at(node))
    }

    /// `hold`'s weapon's rigid frame in the world, from its hand as posed.
    pub(super) fn weapon_frame(&self, hold: &WeaponHold, weapon_arm: &Arm) -> SocketFrame {
        hold.frame(&self.worlds[weapon_arm.chain.end], self.placed)
    }

    pub(super) fn arm(&self, side: ArmSide) -> Option<Arm> {
        let (upper_bone, lower_bone, hand_bone, _) = arm_bones(side);
        let node_of = |bone| {
            self.profile
                .node(bone)
                .filter(|node| *node < self.locals.len() && *node < self.worlds.len())
        };
        let (upper, lower, hand) = (
            node_of(upper_bone)?,
            node_of(lower_bone)?,
            node_of(hand_bone)?,
        );
        let (shoulder, elbow, hand_at) = (self.at(upper), self.at(lower), self.at(hand));
        Some(Arm {
            chain: TwoBoneChain {
                upper_bone,
                upper,
                lower,
                end: hand,
                local_tip: Vec3::ZERO,
            },
            shoulder,
            hand_at,
            length_m: (elbow - shoulder).length() + (hand_at - elbow).length(),
        })
    }

    pub(super) fn hand_turn(&self, arm: &Arm) -> Quat {
        self.turn * self.worlds[arm.chain.end].rotation_quat()
    }

    /// Bends `arm` so its wrist stands at `wrist` (world), as near as the arm reaches, with
    /// the hand turned to `hand_turn` (world), the elbow staying on the side the pose has it.
    /// `false`, and nothing moved, for an arm of no length.
    pub(super) fn reach(&mut self, arm: &Arm, wrist: Vec3, hand_turn: Quat) -> bool {
        let pass = TwoBonePass {
            tip_target: self.unplaced.transform_point(wrist),
            blend: 1.0,
            max_reach_share: ARM_MOST_REACH_SHARE,
            bend_toward: None,
        };
        let (rig, profile) = (self.rig, self.profile);
        if !apply_analytic_two_bone_pass(rig, profile, self.locals, self.worlds, arm.chain, pass) {
            return false;
        }
        let hand = arm.chain.end;
        let above = rig
            .parent(hand)
            .and_then(|parent| self.worlds.get(parent))
            .map_or(Quat::IDENTITY, Mat4::rotation_quat);
        self.locals[hand].rotation =
            (above.inverse() * self.turn.inverse() * hand_turn).normalized();
        recompute_subtree_worlds(rig, self.locals, self.worlds, hand);
        true
    }
}

impl OffHandHold {
    /// Where under a crossbow's stock the resting hand's hold point goes, and the world turn
    /// that takes the hand, turned `hand_now`, there: the palm faces up into the stock, the
    /// fingers lie across the bolt's line, to whichever side they already point.
    fn under_stock(
        &self,
        hand_now: Quat,
        weapon: SocketFrame,
        palm: Vec3,
        fingers: Vec3,
        drop_m: f32,
    ) -> (Vec3, Quat) {
        let (weapon_x, shaft, weapon_z) = weapon.basis();
        let palm = hand_now.rotate(palm);
        let fingers = hand_now.rotate(fingers);
        let side = if weapon_x.dot(fingers) < 0.0 {
            -weapon_x
        } else {
            weapon_x
        };
        let fingers = (fingers - palm * fingers.dot(palm)).normalized();
        (
            weapon.origin + weapon_z * self.along_m - shaft * drop_m,
            fingers.map_or(Quat::IDENTITY, |fingers| {
                frame_turn(fingers, palm, side, shaft)
            }),
        )
    }

    /// What the motion's two hands say of where the weapon points, for a weapon gripped at
    /// `grip` with its tip toward `tip` that would point along `points` without them: the
    /// line through the off hand's grip point and the weapon hand's, and how far to trust it.
    /// Which end of that line is the tip is not read off the hands (a generated motion puts
    /// either hand ahead): it is the end nearer `points`. A staff first takes the side of the
    /// weapon hand whose grip lies nearer the off hand, changing sides only for a grip well
    /// nearer. `None` for a resting hand, a rig without the hand, or hands nearer than half
    /// the grips' spacing.
    pub(super) fn hands_say(
        &mut self,
        posed: &Posed<'_>,
        grip: Vec3,
        tip: Vec3,
        points: Vec3,
    ) -> Option<(Vec3, f32)> {
        let OffHandGrip::Closed { either_side, .. } = self.grip else {
            return None;
        };
        let (_, _, hand_bone, _) = arm_bones(self.side);
        let hand = posed.profile.node(hand_bone)?;
        let hold_at = posed
            .placed
            .transform_point(posed.worlds.get(hand)?.transform_point(self.hold_point));
        if either_side && (self.slide_limit_m == 0. || self.shown.is_none_or(|held| held < 0.2)) {
            let gap = |side: f32| (grip + tip * (self.along_m * side) - hold_at).length();
            if gap(-self.grip_side) < gap(self.grip_side) - STAFF_SIDE_NEARER_M * self.stature {
                self.grip_side = -self.grip_side;
            }
        }
        let between = hold_at - grip;
        let apart = between.length() / self.along_m.abs();
        if apart.is_nan() || apart <= AIM_FROM_APART {
            return None;
        }
        let line = between.normalized()?;
        let hands_say = if line.dot(points) < 0.0 { -line } else { line };
        let off_rad = points.dot(hands_say).clamp(-1.0, 1.0).acos();
        let sure = rising(apart, AIM_FROM_APART, AIM_WHOLE_APART)
            * (1.0
                - rising(
                    off_rad,
                    HANDS_MOST_OFF_RAD,
                    HANDS_MOST_OFF_RAD + HANDS_FADE_RAD,
                ));
        Some((hands_say, sure))
    }

    /// How far behind the chest `target` lies, in the trunk's own frame (its front is square
    /// to the line between the shoulders and to the trunk, so it leans and bows with the
    /// body), less how far it lies above the shoulders (an overhead cut may reach as far
    /// behind as it is above), in metres on a figure of the reference height.
    fn behind_chest_m(&self, posed: &Posed<'_>, arm: &Arm, weapon_arm: &Arm, target: Vec3) -> f32 {
        let to_right = match self.side {
            ArmSide::Left => weapon_arm.shoulder - arm.shoulder,
            ArmSide::Right => arm.shoulder - weapon_arm.shoulder,
        };
        let chest = arm.shoulder.lerp(weapon_arm.shoulder, 0.5);
        let trunk = posed
            .profile
            .node(StandardBone::Hips)
            .filter(|hips| *hips < posed.worlds.len())
            .and_then(|hips| (chest - posed.at(hips)).normalized())
            .unwrap_or(Vec3::UP);
        let front = trunk.cross(to_right).normalized().unwrap_or(Vec3::ZERO);
        let past = target - chest;
        (-past.dot(front) - past.dot(trunk).max(0.0)) / self.stature
    }
}

impl Posed<'_> {
    /// Moves the weapon hand `gives_m` along `toward`, turned as it is; the way it moved, or
    /// `None` when there is nothing to give or the arm cannot be solved.
    fn give_way(&mut self, weapon_arm: &Arm, toward: Vec3, gives_m: f32) -> Option<Vec3> {
        if gives_m <= LEAST_GIVE_M {
            return None;
        }
        let way = toward.normalized()? * gives_m;
        let hand_turn = self.hand_turn(weapon_arm);
        self.reach(weapon_arm, weapon_arm.hand_at + way, hand_turn)
            .then_some(way)
    }
}

/// The share of the hold a pose allows. A resting hand (`gives_share` is `None`) only steadies
/// a weapon the pose brings within its reach, `short_share` being the shortfall over its own
/// arm; a gripping hand holds on while the weapon hand gives way to it, and lets go
/// [`WEAPON_HAND_LETS_GO_MORE`] further (`short_share` is then over the weapon arm). Neither
/// holds a grip behind the chest.
fn allowed_weight(short_share: f32, gives_share: Option<f32>, behind_chest_m: f32) -> f32 {
    let within_reach = match gives_share {
        None => fading(short_share, 0.0, RESTING_LETS_GO_SHARE),
        Some(gives) => fading(short_share, gives, gives + WEAPON_HAND_LETS_GO_MORE),
    };
    let before_chest = fading(
        behind_chest_m,
        OFF_HAND_BEHIND_CHEST_M,
        OFF_HAND_BEHIND_CHEST_M + OFF_HAND_BEHIND_LETS_GO_M,
    );
    let allowed = within_reach * before_chest;
    if allowed.is_nan() { 0.0 } else { allowed }
}

/// Keeps the off hand on a held weapon, on the pose just set (see the module). `locals` and
/// `worlds` are the rig's posed buffers in rig space (`Rig::world_matrices` of `locals`),
/// `figure_placed` takes rig space to the world in metres, and `dt_s` is the motion's time
/// since the last call for this hold. It rewrites the local turns of the arms it moves and
/// refreshes their subtrees in `worlds`, so the weapon is drawn from the weapon hand's matrix
/// as it is afterwards. It allocates nothing for a rig of at most 128 nodes (the crate's
/// two-bone solve keeps its marks on the stack up to there).
///
/// Call it after [`WeaponHold::aim`], which turns the weapon and chooses a staff's side. The
/// weight follows what the pose allows at 5 shares a second of the motion's time; the first
/// call, and one after more than a quarter second, takes it at once. `off` keeps the weight
/// between calls.
///
/// The outcome's weight is 0, and nothing is written, when the rig or the buffers lack an arm
/// bone or `figure_placed` flattens space.
pub fn steady_off_hand(
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    figure_placed: &Mat4,
    off: &mut OffHandHold,
    dt_s: f32,
) -> OffHandOutcome {
    let Some(mut posed) = Posed::new(rig, profile, locals, worlds, figure_placed) else {
        return OffHandOutcome::UNTOUCHED;
    };
    let (Some(arm), Some(weapon_arm)) = (posed.arm(off.side), posed.arm(other(off.side))) else {
        return OffHandOutcome::UNTOUCHED;
    };
    let hand_now = posed.hand_turn(&arm);
    let hold_at =
        figure_placed.transform_point(posed.worlds[arm.chain.end].transform_point(off.hold_point));
    let mut outcome = OffHandOutcome::UNTOUCHED;
    let weapon = posed.weapon_frame(&off.weapon, &weapon_arm);
    let (mut target, onto, gives_share) = match off.grip {
        OffHandGrip::Resting {
            palm,
            fingers,
            drop_m,
        } => {
            let (target, onto) = off.under_stock(hand_now, weapon, palm, fingers, drop_m);
            (target, onto, None)
        }
        // On the second grip: the hand's grip line onto the shaft, both thumbs toward the tip.
        OffHandGrip::Closed {
            grip_axis,
            gives_share,
            ..
        } => {
            let (_, shaft, _) = weapon.basis();
            (
                weapon.origin + shaft * (off.along_m * off.grip_side),
                Quat::from_to(hand_now.rotate(grip_axis), shaft),
                Some(gives_share),
            )
        }
    };
    // Where the wrist stands with the hand on the grip, and how far that is for the arm.
    let mut wrist = target - onto.rotate(hold_at - arm.hand_at);
    if off.slide_limit_m > 0. {
        // Intersect the shaft with the wrist's reach sphere. Let the primary
        // hand share the reach before moving the grip, and ease the return.
        let toward = weapon.basis().1 * (off.along_m.signum() * off.grip_side);
        let radius = OFF_HAND_REACH_SHARE * arm.length_m + 0.20 * weapon_arm.length_m;
        let ray = wrist - arm.shoulder;
        let along = ray.dot(toward);
        let square = radius * radius - ray.dot(ray) + along * along;
        let mut needed = (along - square.max(0.).sqrt()).clamp(0., off.slide_limit_m);
        // During recovery the free end can swing behind the shoulders. Slide
        // before opening the fingers if moving along the shaft clears the chest.
        let behind = off.behind_chest_m(&posed, &arm, &weapon_arm, target);
        if behind > OFF_HAND_BEHIND_CHEST_M {
            let nearest = target - toward * off.slide_limit_m;
            let gain = behind - off.behind_chest_m(&posed, &arm, &weapon_arm, nearest);
            if gain > 0. {
                let fraction = ((behind - OFF_HAND_BEHIND_CHEST_M) / gain).min(1.);
                needed = needed.max(fraction * off.slide_limit_m);
            }
        }
        let slide = eased(off.slide_m, needed, 1.2 * off.stature, dt_s);
        off.slide_m = Some(slide);
        target = target - toward * slide;
        wrist = wrist - toward * slide;
    }
    let short_m = ((wrist - arm.shoulder).length() - OFF_HAND_REACH_SHARE * arm.length_m).max(0.0);
    let short_share = match gives_share {
        None => short_m / arm.length_m,
        Some(_) => short_m / weapon_arm.length_m,
    };
    outcome.behind_chest_m = off.behind_chest_m(&posed, &arm, &weapon_arm, target);
    // Close-set grips on a wide skeleton need both shoulders to share
    // the reach. Let the dominant hand come back toward the midline by
    // the part of the shoulder span the two palm centres cannot bridge.
    let gives_share = gives_share.map(|budget| {
        if matches!(
            off.weapon.class,
            WeaponClass::TwoHandedBlade | WeaponClass::TwoHandedHafted
        ) {
            let span = (arm.shoulder - weapon_arm.shoulder).length();
            let deficit = (span - off.along_m.abs()).max(0.);
            (budget + deficit / weapon_arm.length_m).min(LONG_SHAFT_GIVES_SHARE)
        } else {
            budget
        }
    });
    let wanted = allowed_weight(short_share, gives_share, outcome.behind_chest_m);
    let weight = eased(off.shown, wanted, OFF_HAND_SHARES_PER_S, dt_s).clamp(0.0, 1.0);
    off.shown = Some(weight);
    outcome.weight = weight;
    outcome.grip_gap_m = (hold_at - target).length();
    outcome.reach_share = (wrist - arm.shoulder).length() / arm.length_m;
    if gives_share.is_some() {
        outcome.closed_share = smooth(weight / CLOSED_AT_WEIGHT);
    }
    if weight <= 0.0 {
        return outcome;
    }
    // The weapon hand gives way toward the off shoulder by the shortfall, the weapon with it.
    let gives_m = gives_share.map_or(0.0, |gives| {
        short_m.min(gives * weapon_arm.length_m) * weight
    });
    if let Some(way) = posed.give_way(&weapon_arm, arm.shoulder - wrist, gives_m) {
        target = target + way;
        wrist = wrist + way;
        outcome.weapon_hand_gave_m = gives_m;
    }
    let turn = Quat::IDENTITY.slerp(onto, weight);
    let wrist = if weight >= 1.0 {
        wrist
    } else {
        hold_at.lerp(target, weight) - turn.rotate(hold_at - arm.hand_at)
    };
    if !posed.reach(&arm, wrist, turn * hand_now) {
        outcome.weight = 0.0;
        outcome.closed_share = 0.0;
        off.shown = Some(0.0);
    }
    outcome
}
