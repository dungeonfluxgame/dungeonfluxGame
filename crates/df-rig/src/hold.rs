//! A weapon in the hand of a figure of any size
//! (`planning/battle-weapon-rigging-architecture.md`, "Weapon in hand"): the hand measured
//! from the model's own skin ([`HandMeasure`]), the weapon's handle fitted to it and placed in
//! it ([`WeaponHold`]), the fingers closed around the handle by reshaping the bind-pose skin
//! ([`ClosedHand`]), the weapon pointed as a held weapon would each frame
//! ([`WeaponHold::aim`]), the off hand kept on a two-handed weapon's second grip or under a
//! crossbow's stock ([`OffHandHold`], [`steady_off_hand`]), and a shield strapped to the
//! forearm and faced away from the chest ([`ShieldStrap`]).
//!
//! It measures and places; it loads no file and draws nothing. How long a weapon is drawn for
//! its wielder is the caller's rule: every fit takes the weapon's scale as given. Bad input (a
//! hand with no skin, a size that is not a positive number) is a [`RigError::InvalidHold`],
//! never a panic.
mod aim;
mod close;
mod measure;
mod off_hand;

pub use close::{ClosedHand, ClosedVertex};
pub use measure::{HandMeasure, PalmVotes};
pub use off_hand::{GripWrists, OffHandHold, OffHandOutcome, steady_off_hand};

use crate::error::{HoldCause, RigError};
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::profile::RigProfile;
use crate::skeleton::StandardBone;
use crate::socket::{SHIELD_STANDOFF, SocketFrame};
use crate::solver::{ArmSide, arm_bones};
use crate::weapon::{WeaponClass, WeaponMeta};

/// A handle's thickness, as drawn, against the length of the hand that holds it.
const HANDLE_SHARE_OF_HAND: f32 = 0.19;
/// The least and most of its own thickness a handle is drawn at to fit a hand: it is slimmed,
/// never fattened.
const MINIMUM_GIRTH: f32 = 0.35;
const MAXIMUM_GIRTH: f32 = 1.0;
/// A hand's length against its owner's height. A measure outside this (skin the hand bone does
/// not own, a mitten of armour) is brought back inside it before a handle is fitted.
const LEAST_HAND_OF_HEIGHT: f32 = 0.09;
const MOST_HAND_OF_HEIGHT: f32 = 0.13;
/// A handle's half thickness, in metres at weapon scale 1, when the weapon's record has none
/// (a manifest written before handles were measured).
const DEFAULT_HANDLE_HALF_M: f32 = 0.018;
/// The radius of a shield's grip bar, in metres at weapon scale 1.
const SHIELD_BAR_RADIUS_M: f32 = 0.016;
/// The most a strapped shield turns about its forearm to face away from the chest, and how
/// fast, in radians and radians a second.
const MOST_SHIELD_TURN_RAD: f32 = 1.7;
const SHIELD_TURN_RAD_PER_S: f32 = 6.0;
/// The least a forearm's middle stands off the chest, square to the arm, to say which way is
/// away from it, in world metres.
const LEAST_AWAY_M: f32 = 0.05;
/// A step of the motion's time longer than this (a scrub, a cut) takes an eased value at once.
const MOST_EASED_STEP_S: f32 = 0.067;
const HISTORY_RESET_S: f32 = 0.50;

fn invalid(cause: HoldCause) -> RigError {
    RigError::InvalidHold { cause }
}

/// `from` moved toward `wanted` by at most `most_per_s` a second over `dt_s` clamped to
/// [`MOST_EASED_STEP_S`]; `wanted` itself on the first frame (`from` is `None`) or after a
/// genuine cut/off-screen jump beyond [`HISTORY_RESET_S`].
fn eased(from: Option<f32>, wanted: f32, most_per_s: f32, dt_s: f32) -> f32 {
    match from {
        Some(from) if dt_s.is_finite() && dt_s.abs() > 0.0 && dt_s.abs() <= HISTORY_RESET_S => {
            let most = most_per_s * dt_s.abs().min(MOST_EASED_STEP_S);
            from + (wanted - from).clamp(-most, most)
        }
        Some(from) if dt_s == 0.0 => from,
        _ => wanted,
    }
}

fn positive(size: f32) -> Result<f32, RigError> {
    if size.is_finite() && size > 0.0 {
        Ok(size)
    } else {
        Err(invalid(HoldCause::InvalidSize))
    }
}

/// A weapon placed in a measured hand: sized for its wielder, its handle fitted to the hand,
/// its grip where the closed fingers hold it. [`WeaponHold::aim`] keeps in it where the
/// weapon last pointed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponHold {
    /// The hand that holds it.
    pub side: ArmSide,
    /// The held weapon's class.
    pub class: WeaponClass,
    /// The weapon's place in the hand bone's own frame and units (scaled, turned, then moved):
    /// its world matrix is the hand bone's times this one's. Its shaft (`+Y`) runs along the
    /// grip toward the thumb, its edge (`+Z`) the way the knuckles head, canted by the
    /// weapon's grip cant about its own `+X`.
    pub in_hand: Transform,
    /// The scale the weapon is drawn at along its length, as given.
    pub size: f32,
    /// The wielder's height in metres, as given.
    pub wielder_height_m: f32,
    /// How much thinner the weapon is drawn across its handle so the handle fits the hand (1
    /// is as the file has it, and the most). A crossbow's is 1.
    pub girth: f32,
    /// The radius the fingers close on ([`HandMeasure::close`]), in metres.
    pub handle_radius_m: f32,
    /// The weapon's length as drawn, in metres, and how much of it lies toward the tip of the
    /// grip and toward the butt.
    length_m: f32,
    tip_m: f32,
    butt_m: f32,
    /// Where [`WeaponHold::aim`] pointed the weapon on the last frame, in the world; `None`
    /// before the first.
    pointed: Option<Vec3>,
}

impl WeaponHold {
    /// Fits the weapon `meta` describes to `hand`, drawn at `weapon_scale` along its length
    /// for a wielder `wielder_height_m` tall. The handle's thickness as drawn becomes 0.19 of
    /// the hand's length, as far as a girth between 0.35 and 1 allows (slimmed, never
    /// fattened); the hand's length counts as between 0.09 and 0.13 of the wielder's height,
    /// so a hand measured wrongly does not make a rod or a log of the handle. The handle's
    /// half thickness is the weapon's own record ([`WeaponMeta::primary_handle_half_m`]), or
    /// 0.018 m when it has none. A bow or crossbow keeps its rendered thickness.
    ///
    /// Errors: [`RigError::InvalidHold`] with [`HoldCause::InvalidSize`] for a scale or a
    /// height that is not finite and positive.
    pub fn new(
        hand: &HandMeasure,
        meta: &WeaponMeta,
        weapon_scale: f32,
        wielder_height_m: f32,
    ) -> Result<Self, RigError> {
        let (girth, handle_radius_m) =
            Self::handle_fit(hand, meta, weapon_scale, wielder_height_m)?;
        Self::from_handle(
            hand,
            meta,
            weapon_scale,
            wielder_height_m,
            girth,
            handle_radius_m,
        )
    }

    /// Cross-section scale and contact radius shared by the carried mesh,
    /// the held mesh and both palms. Inputs are the rendered length scale
    /// and character height in metres. Bow dimensions include the mesh's
    /// baked section correction before this calculation.
    /// Returns an invalid-size error for nonfinite or nonpositive sizes.
    pub fn handle_fit(
        hand: &HandMeasure,
        meta: &WeaponMeta,
        size: f32,
        height_m: f32,
    ) -> Result<(f32, f32), RigError> {
        positive(size)?;
        positive(height_m)?;
        let halves = meta
            .primary_handle_half_m
            .filter(|halves| halves.iter().all(|half| half.is_finite() && *half > 0.0))
            .unwrap_or([DEFAULT_HANDLE_HALF_M; 2]);
        let thickness_m = (halves[0] + halves[1]) * size;
        let hand_length_m = hand.length_m.clamp(
            LEAST_HAND_OF_HEIGHT * height_m,
            MOST_HAND_OF_HEIGHT * height_m,
        );
        let girth = if matches!(meta.class, WeaponClass::Crossbow | WeaponClass::Bow) {
            1.0
        } else {
            (HANDLE_SHARE_OF_HAND * hand_length_m / thickness_m).clamp(MINIMUM_GIRTH, MAXIMUM_GIRTH)
        };
        Ok((girth, thickness_m * girth / 2.0))
    }

    fn from_handle(
        hand: &HandMeasure,
        meta: &WeaponMeta,
        size: f32,
        height_m: f32,
        girth: f32,
        handle_radius_m: f32,
    ) -> Result<Self, RigError> {
        // The shaft runs toward the thumb, the edge the way the knuckles face.
        let shaft = hand.grip_axis();
        let flat = shaft
            .cross(hand.knuckle_heading())
            .normalized()
            .ok_or(invalid(HoldCause::DegenerateHand))?;
        let grip = SocketFrame {
            origin: hand.handle_middle_m(handle_radius_m) * (1.0 / hand.bone_unit_m),
            rotation: Quat::from_basis(flat, shaft, flat.cross(shaft)),
        }
        .with_grip_cant(meta.grip_cant_deg);
        let unit = size / hand.bone_unit_m;
        let across = unit * girth;
        Ok(Self {
            side: hand.side,
            class: meta.class,
            in_hand: Transform {
                translation: grip.origin,
                rotation: grip.rotation,
                scale: Vec3::new(across, unit, across),
            },
            size,
            wielder_height_m: height_m,
            girth,
            handle_radius_m,
            length_m: meta.length_m * size,
            tip_m: meta.tip_offset_m[1] * size,
            butt_m: ((meta.length_m - meta.tip_offset_m[1]) * size).max(0.0),
            pointed: None,
        })
    }

    /// The weapon's rigid frame in the world (its grip and its turn, no scale) for the hand
    /// bone's world matrix `hand_world` in rig space and the figure's placement
    /// `figure_placed` (rig space to world).
    #[must_use]
    pub fn frame(&self, hand_world: &Mat4, figure_placed: &Mat4) -> SocketFrame {
        let hand_turn = figure_placed.rotation_quat() * hand_world.rotation_quat();
        SocketFrame {
            origin: figure_placed
                .transform_point(hand_world.transform_point(self.in_hand.translation)),
            rotation: (hand_turn * self.in_hand.rotation).normalized(),
        }
    }
}

/// A shield strapped to the forearm above a measured hand: midway along it on the back of the
/// arm, its face out and its height along the arm toward the wrist (the rule of
/// [`crate::WeaponSocket::LeftForearm`], for either arm), the fist closed on its grip bar.
/// [`ShieldStrap::face_out`] then turns it about the forearm each frame so its face looks away
/// from the chest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShieldStrap {
    /// The arm that carries it: its lower arm bone.
    pub side: ArmSide,
    /// The shield's place in the forearm bone's own frame and units (scaled, turned, then
    /// moved): its world matrix is the forearm bone's times this one's.
    pub on_forearm: Transform,
    /// The radius of the grip bar the fist closes on ([`HandMeasure::close`]), in metres.
    pub bar_radius_m: f32,
    /// In the forearm bone's frame: the wrist, the way along the arm to it, the way out of the
    /// back of the arm, and how far off the bone the shield sits.
    wrist: Vec3,
    along: Vec3,
    out: Vec3,
    standoff: f32,
    /// How far the shield is turned about the forearm, in radians; `None` before the first
    /// frame.
    turned_rad: Option<f32>,
}

impl ShieldStrap {
    /// Straps a shield drawn at `weapon_scale` to the forearm above `hand`.
    ///
    /// Errors: [`RigError::InvalidHold`] with [`HoldCause::InvalidSize`] for a scale that is
    /// not finite and positive; [`RigError::MissingBones`] when the rig has no forearm of any
    /// length above the hand.
    pub fn new(hand: &HandMeasure, weapon_scale: f32) -> Result<Self, RigError> {
        let size = positive(weapon_scale)?;
        let (_, lower_bone, _, _) = arm_bones(hand.side);
        let forearm = hand.forearm.ok_or(RigError::MissingBones {
            bones: vec![lower_bone],
        })?;
        let length = forearm.wrist.length();
        let mut strap = Self {
            side: hand.side,
            on_forearm: Transform {
                scale: Vec3::splat(size / forearm.unit_m),
                ..Transform::IDENTITY
            },
            bar_radius_m: SHIELD_BAR_RADIUS_M * size,
            wrist: forearm.wrist,
            along: forearm.wrist * (1.0 / length),
            out: forearm.out,
            standoff: SHIELD_STANDOFF * length,
            turned_rad: None,
        };
        strap.face(0.0);
        Ok(strap)
    }

    /// Places the shield turned `turned_rad` about the forearm from the back of the arm.
    fn face(&mut self, turned_rad: f32) {
        let faces = Quat::from_axis_angle(self.along, turned_rad).rotate(self.out);
        self.on_forearm.rotation = Quat::from_basis(self.along.cross(faces), self.along, faces);
        self.on_forearm.translation = self.wrist * 0.60 + faces * self.standoff;
    }

    /// Turns the shield about its forearm so its face looks away from the chest, on the pose
    /// just set: the forearm's own twist, which generated motions do not carry. `worlds` are
    /// the rig's posed matrices in rig space, `figure_placed` takes rig space to the world in
    /// metres, and `dt_s` is the motion's time since the last call. The turn is at most 1.7
    /// radians either way and eased at 6 radians a second; the first call, and one after more
    /// than a quarter second of the motion's time, takes it at once. It rewrites
    /// [`ShieldStrap::on_forearm`] and returns the turn, in radians. It allocates nothing.
    ///
    /// The shield stays as it is when the rig or `worlds` lack the forearm or an upper arm.
    pub fn face_out(
        &mut self,
        profile: &RigProfile,
        worlds: &[Mat4],
        figure_placed: &Mat4,
        dt_s: f32,
    ) -> f32 {
        let (_, lower_bone, _, _) = arm_bones(self.side);
        let world_of = |bone| profile.node(bone).and_then(|node| worlds.get(node));
        let now = self.turned_rad.unwrap_or(0.0);
        let (Some(forearm), Some(left), Some(right)) = (
            world_of(lower_bone),
            world_of(StandardBone::LeftUpperArm),
            world_of(StandardBone::RightUpperArm),
        ) else {
            return now;
        };
        let turn = figure_placed.rotation_quat() * forearm.rotation_quat();
        let (along, out) = (turn.rotate(self.along), turn.rotate(self.out));
        let at = |point: Vec3| figure_placed.transform_point(point);
        let chest = at(left.translation()).lerp(at(right.translation()), 0.5);
        let away = at(forearm.transform_point(self.wrist * 0.5)) - chest;
        let away = away - along * away.dot(along);
        let wanted = away
            .normalized()
            .filter(|_| away.length() > LEAST_AWAY_M)
            .map_or(now, |away| {
                out.cross(away)
                    .dot(along)
                    .atan2(out.dot(away))
                    .clamp(-MOST_SHIELD_TURN_RAD, MOST_SHIELD_TURN_RAD)
            });
        let turned = eased(self.turned_rad, wanted, SHIELD_TURN_RAD_PER_S, dt_s);
        self.turned_rad = Some(turned);
        self.face(turned);
        turned
    }
}
