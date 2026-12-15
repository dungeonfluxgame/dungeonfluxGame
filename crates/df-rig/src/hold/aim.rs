//! Where a held weapon points ([`WeaponHold::aim`]). Generated motions carry no usable wrist
//! angle, and their two hands cross, meet or lie across the weapon at the bottom of a strike,
//! so the weapon hand is turned about its grip each frame to point the weapon as a held
//! weapon would: away from the body's middle, somewhat up and toward the way the body faces;
//! on in the arm's own line as the weapon arm straightens; along the line of the motion's two
//! hands while they stand apart as the grips do and near that; and with neither end in the
//! floor. The weapon's direction is kept in the world and trails what is wanted as a thing
//! with weight does, so it never swings or swaps ends in one frame, whatever the motion's
//! wrist does.
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::profile::RigProfile;
use crate::rig::Rig;
use crate::skeleton::StandardBone;
use crate::solver::{ArmSide, arm_bones};
use crate::weapon::WeaponClass;

use super::off_hand::{Arm, OffHandHold, Posed, other, rising};
use super::{MOST_EASED_STEP_S, WeaponHold};

/// The body's middle, as a share of the way from the hips to between the shoulders.
const BODY_MIDDLE_UP_SHARE: f32 = 0.35;
/// How far a weapon is turned to point away from the body's middle, at most; it starts to
/// from the first share of the weapon arm's length between that middle and the grip, and is
/// turned that far from the second.
const POINTS_AWAY_SHARE: f32 = 0.75;
const AWAY_FROM_ARM_SHARE: f32 = 0.25;
const AWAY_WHOLE_ARM_SHARE: f32 = 0.5;
/// How much a weapon that points away from the body leans up, and toward the way the body
/// faces (hands drawn back to the hip for a thrust still point it ahead): added to the unit
/// way out.
const POINTS_UP_BIAS: f32 = 0.9;
const POINTS_AHEAD_BIAS: f32 = 0.6;
/// The weapon arm counts as straightening from this share of its length between shoulder and
/// grip, and as straight from the second.
const ARM_STRAIGHT_FROM: f32 = 0.6;
const ARM_STRAIGHT_WHOLE: f32 = 0.9;
/// Bones with their height above the floor, in metres, when they are the body's lowest: the
/// feet of a figure on its feet; the hips, chest and head of one lying down.
const BONES_ABOVE_FLOOR_M: [(StandardBone, f32); 5] = [
    (StandardBone::LeftFoot, 0.08),
    (StandardBone::RightFoot, 0.08),
    (StandardBone::Hips, 0.12),
    (StandardBone::UpperChest, 0.12),
    (StandardBone::Head, 0.10),
];
/// How far above the floor a weapon's ends stay, in metres, and the least length of an end
/// worth keeping off it.
const WEAPON_CLEARS_FLOOR_M: f32 = 0.03;
const LEAST_END_M: f32 = 1e-3;
/// A weapon whose level part is shorter than the first (of its unit direction) counts as near
/// straight down, and is laid toward the way the body faces: in full once the floor lifts its
/// direction by the second.
const LAID_FROM_LEVEL: f32 = 0.5;
const LAID_FROM_LIFT: f32 = 0.3;
/// How long a held weapon takes to follow its hands, in seconds: this, and this more for each
/// metre of its length; and the fastest it turns (a hard cut's speed), in radians a second.
const AIM_TRAILS_S: f32 = 0.04;
const AIM_TRAILS_S_PER_M: f32 = 0.035;
const AIM_RAD_PER_S: f32 = 25.0;
/// The least turn worth following or solving for, in radians, and the least the floor lifts
/// a unit direction by.
const LEAST_TRAIL_RAD: f32 = 1e-4;
const LEAST_AIM_RAD: f32 = 1e-3;
const LEAST_LIFT: f32 = 1e-4;

/// Whether a weapon of `class` is pointed by [`WeaponHold::aim`]: the blades, hafts, daggers,
/// wands, polearms and staffs. A bow, a crossbow, a shield or a thrown weapon keeps the
/// motion's wrist.
pub(super) fn is_pointed(class: WeaponClass) -> bool {
    match class {
        WeaponClass::OneHandedBlade
        | WeaponClass::OneHandedHafted
        | WeaponClass::Dagger
        | WeaponClass::Wand
        | WeaponClass::TwoHandedBlade
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::Staff => true,
        WeaponClass::Bow | WeaponClass::Crossbow | WeaponClass::Shield | WeaponClass::Thrown => {
            false
        }
    }
}

/// `from` turned `share` of the way onto `to` (both unit).
fn toward(from: Vec3, to: Vec3, share: f32) -> Vec3 {
    Quat::IDENTITY
        .slerp(Quat::from_to(from, to), share)
        .rotate(from)
}

/// The angle between two unit directions, in radians.
fn angle_between(a: Vec3, b: Vec3) -> f32 {
    a.dot(b).clamp(-1.0, 1.0).acos()
}

fn level(way: Vec3) -> Vec3 {
    Vec3::new(way.x, 0.0, way.z)
}

/// What a posed body says of a weapon gripped in one of its hands.
struct Body {
    /// The body's middle.
    middle: Vec3,
    /// The way the body faces, level: square to the line of the shoulders. Zero when that
    /// line stands upright.
    ahead: Vec3,
}

impl Body {
    /// `None` for a rig without hips or the shoulder opposite `arm`, on `side`.
    fn new(posed: &Posed<'_>, arm: &Arm, side: ArmSide) -> Option<Self> {
        let hips = posed.bone_at(StandardBone::Hips)?;
        let other_shoulder = posed.bone_at(arm_bones(other(side)).0)?;
        let left_to_right = match side {
            ArmSide::Right => arm.shoulder - other_shoulder,
            ArmSide::Left => other_shoulder - arm.shoulder,
        };
        Some(Self {
            middle: hips.lerp(arm.shoulder.lerp(other_shoulder, 0.5), BODY_MIDDLE_UP_SHARE),
            ahead: level(Vec3::UP.cross(left_to_right))
                .normalized()
                .unwrap_or(Vec3::ZERO),
        })
    }
}

/// The floor's height in the world, with the weapon's clearance, read off the body: under the
/// lower foot, or under the trunk and head of a figure lying down. `None` for a rig with none
/// of those bones.
fn floor_y(posed: &Posed<'_>) -> Option<f32> {
    BONES_ABOVE_FLOOR_M
        .iter()
        .filter_map(|(bone, above_m)| Some(posed.bone_at(*bone)?.y - above_m))
        .reduce(f32::min)
        .map(|floor_y| floor_y + WEAPON_CLEARS_FLOOR_M)
}

impl WeaponHold {
    /// Where the body and the weapon arm point a weapon gripped at `grip`, and how far to
    /// turn it there from the motion's wrist: away from the body's middle, somewhat up and
    /// ahead (up from hands held overhead, ahead from hands before the belly or drawn back to
    /// the hip), more the further the grip is from that middle; and on in the arm's own line
    /// as the arm straightens (an arm hanging down carries it on ahead of the body: a cut
    /// ends before the feet).
    fn by_body_and_arm(body: Option<&Body>, arm: &Arm, grip: Vec3, tip: Vec3) -> (Vec3, f32) {
        let ahead = body.map_or(Vec3::ZERO, |body| body.ahead);
        let (mut points, mut share) = body.map_or((tip, 0.0), |body| {
            let away = grip - body.middle;
            let far = rising(
                away.length() / arm.length_m,
                AWAY_FROM_ARM_SHARE,
                AWAY_WHOLE_ARM_SHARE,
            );
            let points = away.normalized().unwrap_or(Vec3::ZERO)
                + Vec3::UP * POINTS_UP_BIAS
                + ahead * POINTS_AHEAD_BIAS;
            (points.normalized().unwrap_or(tip), POINTS_AWAY_SHARE * far)
        });
        let out = grip - arm.shoulder;
        let straight = rising(
            out.length() / arm.length_m,
            ARM_STRAIGHT_FROM,
            ARM_STRAIGHT_WHOLE,
        );
        let carried = out
            .normalized()
            .and_then(|out| (out + ahead * (POINTS_AHEAD_BIAS * (-out.y).max(0.0))).normalized());
        if let Some(carried) = carried.filter(|_| straight > 0.0) {
            points = toward(points, carried, straight);
            share = share.max(straight);
        }
        (points, share)
    }

    /// The direction nearest `points` that keeps both ends of the weapon gripped at `grip`
    /// off the floor at `floor_y`; `ahead` says which way a weapon pointing near straight
    /// down is laid, more as the floor lifts it more, so the way it is laid never jumps. A
    /// grip too near the floor for either end lays the weapon level.
    fn off_the_floor(&self, floor_y: Option<f32>, points: Vec3, grip: Vec3, ahead: Vec3) -> Vec3 {
        let Some(above_m) = floor_y.map(|floor_y| grip.y - floor_y) else {
            return points;
        };
        let least = if self.tip_m > LEAST_END_M {
            -above_m / self.tip_m
        } else {
            f32::NEG_INFINITY
        };
        let most = if self.butt_m > LEAST_END_M {
            above_m / self.butt_m
        } else {
            f32::INFINITY
        };
        let y = if least > most {
            0.0
        } else {
            points.y.max(least).min(most)
        }
        .clamp(-1.0, 1.0);
        let lift = (y - points.y).abs();
        if lift.is_nan() || lift < LEAST_LIFT {
            return points;
        }
        let mut flat = level(points);
        if let Some(laid) = level(ahead).normalized() {
            let near_upright = (LAID_FROM_LEVEL - flat.length()).max(0.0);
            flat = flat + laid * (rising(lift, 0.0, LAID_FROM_LIFT) * near_upright);
        }
        flat.normalized()
            .filter(|_| flat.length() >= LEAST_LIFT)
            .map_or(points, |flat| flat * (1.0 - y * y).sqrt() + Vec3::UP * y)
    }

    /// The direction the weapon is shown along this frame: `wanted` at once on the first
    /// frame or after a jump in the motion's time; else where it pointed last, turned toward
    /// `wanted` as a thing with weight follows (a longer weapon slower) and no faster than a
    /// hard cut.
    fn trailing(&self, wanted: Vec3, dt_s: f32) -> Vec3 {
        let raw_s = dt_s.abs();
        let Some(last) = self.pointed.filter(|_| raw_s <= super::HISTORY_RESET_S) else {
            return wanted;
        };
        if raw_s == 0.0 {
            return last;
        }
        let since_s = raw_s.min(MOST_EASED_STEP_S);
        let turn_rad = angle_between(last, wanted);
        if turn_rad.is_nan() || turn_rad <= LEAST_TRAIL_RAD {
            return wanted;
        }
        let trails_s = AIM_TRAILS_S + AIM_TRAILS_S_PER_M * self.length_m;
        let goes_rad =
            (turn_rad * (1.0 - (-since_s / trails_s).exp())).min(AIM_RAD_PER_S * since_s);
        toward(last, wanted, goes_rad / turn_rad)
    }

    /// Points the weapon as a held weapon would, on the pose just set (see the module): turns
    /// the weapon hand about the weapon's grip through its arm's two-bone solve. Call it each
    /// frame before [`super::steady_off_hand`], for one-handed weapons too; `off` is the off
    /// hand readied for this weapon, if it has one. `locals` and `worlds` are the rig's posed
    /// buffers in rig space (`Rig::world_matrices` of `locals`), `figure_placed` takes rig
    /// space to the world in metres (up is `+Y`), and `dt_s` is the motion's time since the
    /// last call for this hold. It rewrites the weapon arm's local turns and refreshes its
    /// subtree in `worlds`, and returns how far it turned the weapon from the motion's wrist,
    /// in radians. It allocates nothing for a rig of at most 128 nodes.
    ///
    /// The direction wanted is the motion's own, turned:
    /// - away from the body's middle (0.35 of the way from the hips to between the shoulders)
    ///   through the grip, leaning up (0.9) and toward the way the body faces (0.6), by up to
    ///   0.75 of the way as the grip stands 0.25 to 0.5 of the arm's length from that middle;
    /// - on in the line from shoulder to grip as the weapon arm straightens (0.6 to 0.9 of
    ///   its length between them), wholly when straight; an arm hanging down carries it
    ///   ahead of the body;
    /// - onto the line through the motion's two hands while the off hand is more than 0.5
    ///   (wholly at 0.9) of the grips' spacing from the weapon's grip and that line is within
    ///   0.8 radians (fading to nothing by 1.3) of the direction above. The tip's end of the
    ///   line is the end nearer that direction, never read off the hands' order. A staff's
    ///   off hand first takes the nearer side of the weapon hand, and keeps that choice in
    ///   `off`;
    /// - so that neither end is under the floor: the lowest of the feet less 0.08 m, the hips
    ///   and upper chest less 0.12 m and the head less 0.10 m, plus 0.03 m. A weapon near
    ///   straight down is laid toward the way the body faces.
    ///
    /// The weapon's direction is kept in the world. Each frame it trails the direction
    /// wanted with a time constant of 0.04 s and 0.035 s more a metre of the weapon's length,
    /// at 25 radians a second at most, and is kept off the floor again; the first call, and
    /// one after more than a quarter second of the motion's time, takes the direction wanted
    /// at once.
    ///
    /// Nothing is written, and 0 returned, for a weapon that keeps the motion's wrist (a bow,
    /// a crossbow, a shield, a thrown weapon), when the rig or the buffers lack an arm bone,
    /// or when `figure_placed` flattens space.
    #[expect(
        clippy::too_many_arguments,
        reason = "the posed figure's five parts as steady_off_hand takes them, plus the off hand"
    )]
    pub fn aim(
        &mut self,
        rig: &Rig,
        profile: &RigProfile,
        locals: &mut [Transform],
        worlds: &mut [Mat4],
        figure_placed: &Mat4,
        off: Option<&mut OffHandHold>,
        dt_s: f32,
    ) -> f32 {
        if !is_pointed(self.class) {
            return 0.0;
        }
        let Some(mut posed) = Posed::new(rig, profile, locals, worlds, figure_placed) else {
            return 0.0;
        };
        let Some(arm) = posed.arm(self.side) else {
            return 0.0;
        };
        let weapon = posed.weapon_frame(self, &arm);
        let (grip, (_, tip, _)) = (weapon.origin, weapon.basis());
        let body = Body::new(&posed, &arm, self.side);
        let ahead = body.as_ref().map_or(Vec3::ZERO, |body| body.ahead);
        let floor_y = floor_y(&posed);
        let (mut points, mut share) = Self::by_body_and_arm(body.as_ref(), &arm, grip, tip);
        if let Some((hands_say, sure)) =
            off.and_then(|off| off.hands_say(&posed, grip, tip, points))
        {
            points = toward(points, hands_say, sure);
            share = share.max(sure);
        }
        // The floor is a hard limit: on the direction wanted, and again on the one shown.
        let wanted = self.off_the_floor(floor_y, toward(tip, points, share), grip, ahead);
        let shown = self.off_the_floor(floor_y, self.trailing(wanted, dt_s), grip, ahead);
        let turned_rad = angle_between(tip, shown);
        self.pointed = (!turned_rad.is_nan()).then_some(shown);
        if turned_rad.is_nan() || turned_rad < LEAST_AIM_RAD {
            return 0.0;
        }
        let aim = Quat::from_to(tip, shown);
        let wrist = grip + aim.rotate(arm.hand_at - grip);
        if posed.reach(&arm, wrist, aim * posed.hand_turn(&arm)) {
            turned_rad
        } else {
            0.0
        }
    }
}
