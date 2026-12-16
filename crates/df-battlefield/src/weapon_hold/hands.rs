use df_rig::{ArmSide, Convention, HandMeasure, RigProfile, RiggedModel, SkinnedMesh};
#[cfg(any(target_arch = "wasm32", test))]
use df_rig::{Mat4, Vec3, WeaponClass, WeaponHold, WeaponSocket};

#[cfg(any(target_arch = "wasm32", test))]
use super::hand_bone;
use super::{HeldPose, other};
#[cfg(any(target_arch = "wasm32", test))]
use crate::weapons::WeaponSlotKind;

/// The steps a hand's closing is told in: the skin is written again only when the fingers
/// have moved by one.
const CLOSING_STEPS: f32 = 50.0;

/// Centre of the curl around the string, measured in the same hand frame
/// as the deformed finger vertices. Recompute after the final torso turn.
#[cfg(any(target_arch = "wasm32", test))]
const STRING_RADIUS: f32 = 0.003;

/// A model's two hands as measured from its skin, at the size it is drawn: measured once per
/// character, read by every figure of it.
#[derive(Debug, Clone, PartialEq)]
pub struct FigureHands {
    right: Option<HandMeasure>,
    left: Option<HandMeasure>,
}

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

/// How one hand's fingers are closed: on a handle of `radius_m`, `amount` of the way (0 open
/// as the model has them, 1 closed), in steps of a fiftieth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandClosing {
    pub radius_m: f32,
    pub amount: f32,
}

/// How the fingers of the right hand, then of the left, are closed on what `held` has them
/// hold: a weapon hand wholly on its handle, an off hand as far as its hold is on its grip
/// ([`df_rig::OffHandOutcome::closed_share`]), a shield arm's fist on the grip bar. `None` for a hand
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
