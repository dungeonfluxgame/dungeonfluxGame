//! Species-agnostic bone sockets derived from a [`RigProfile`]'s bind skeleton
//! (`planning/battle-weapon-rigging-architecture.md`, Section 1.2). Every extracted
//! [`SocketFrame`] is strictly rigid orthonormal (`scale = 1.0`) in battlefield world metres,
//! stripping Mixamo root `0.01` scales and character height scales so metre-normalized weapons
//! attach identically across Halflings, Dwarves, Humans, and Goliaths with zero per-hero offsets.

use serde::{Deserialize, Serialize};

use crate::convention::Convention;
use crate::math::{Mat4, Quat, Transform, Vec3};
use crate::rig::Rig;
use crate::skeleton::{BONE_COUNT, StandardBone};

/// Number of canonical weapon and stow sockets on every humanoid rig.
pub const SOCKET_COUNT: usize = 7;

/// Standard human reference height used to scale wielder weapons proportionally.
pub(crate) const REFERENCE_HEIGHT_M: f32 = 1.75;
/// Upper height cutoff for Tiny creatures (e.g. `0.60 m` sprites/imps).
const TINY_HEIGHT_MAX_M: f32 = 0.75;
/// Upper height cutoff for Small creatures (e.g. `0.90 m` Halfling through `1.30 m` Gnome).
const SMALL_HEIGHT_MAX_M: f32 = 1.35;
/// Upper height cutoff for Medium creatures (e.g. `1.40 m` Dwarf through `2.30 m` Goliath).
const MEDIUM_HEIGHT_MAX_M: f32 = 2.30;
/// Weapon scale factor for Tiny creatures.
const TINY_WEAPON_SCALE: f32 = 0.45;
/// Weapon scale factor for Small creatures.
const SMALL_WEAPON_SCALE: f32 = 0.78;
/// Lower bound of proportional weapon scaling for Medium creatures.
const MEDIUM_WEAPON_SCALE_MIN: f32 = 0.88;
/// Upper bound of proportional weapon scaling for Medium creatures.
const MEDIUM_WEAPON_SCALE_MAX: f32 = 1.18;
/// Safety upper bound on weapon scaling for Gargantuan monsters.
const MAXIMUM_WEAPON_SCALE: f32 = 4.0;

/// How far off the forearm bone, in forearm lengths, a shield's inner face sits (about 0.08 m
/// on a 0.26 m forearm: 0.04 m of forearm and at least 0.03 m of strap and padding).
pub(crate) const SHIELD_STANDOFF: f32 = 0.17;

/// Anatomical wrist-to-tip ratio below which a single hand tip node is classified as an MCP
/// knuckle (`HandMiddle1`) rather than a fingertip (`HandMiddle4`).
const KNUCKLE_TO_FOREARM_THRESHOLD: f32 = 0.52;

/// Closed set of attachment sockets on every humanoid figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponSocket {
    RightHand,
    LeftHand,
    LeftForearm,
    BackDiagonal,
    BackCenter,
    LeftHip,
    RightHip,
}

/// Alias matching the architecture specification's socket identifier name.
pub type SocketId = WeaponSocket;

impl WeaponSocket {
    /// Every canonical socket in index order.
    pub const ALL: [Self; SOCKET_COUNT] = [
        Self::RightHand,
        Self::LeftHand,
        Self::LeftForearm,
        Self::BackDiagonal,
        Self::BackCenter,
        Self::LeftHip,
        Self::RightHip,
    ];

    /// Closed snake_case key matching serde serialization.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::RightHand => "right_hand",
            Self::LeftHand => "left_hand",
            Self::LeftForearm => "left_forearm",
            Self::BackDiagonal => "back_diagonal",
            Self::BackCenter => "back_center",
            Self::LeftHip => "left_hip",
            Self::RightHip => "right_hip",
        }
    }

    /// Parses a closed socket key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|socket| socket.key() == key)
    }

    /// Its slot index in [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Preferred standard bone driving this socket (torso sockets fall back to `Chest`/`Spine`).
    #[must_use]
    pub const fn parent_bone(self) -> StandardBone {
        match self {
            Self::RightHand => StandardBone::RightHand,
            Self::LeftHand => StandardBone::LeftHand,
            Self::LeftForearm => StandardBone::LeftLowerArm,
            Self::BackDiagonal | Self::BackCenter => StandardBone::UpperChest,
            Self::LeftHip | Self::RightHip => StandardBone::Hips,
        }
    }
}

/// How a hand's palm grip center was measured from the rig's bind skeleton.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandTipKind {
    /// Finger-rigged skeleton: `HandMiddle1` (MCP knuckle) is present.
    Knuckle,
    /// Fingerless Meshy Mixamo rig (`include_fingers: false`): only `HandMiddle4` (fingertip).
    Fingertip,
    /// Minimal skeleton with no hand tip nodes: derived from `LowerArm -> Hand` forearm length.
    ForearmFallback,
}

/// Precomputed bind-pose palm measurement for one hand on a [`crate::RigProfile`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandMetric {
    pub tip_kind: HandTipKind,
    /// Measured wrist-to-tip (or forearm fallback) span in the rig's world bind units.
    pub span_rig_units: f32,
    /// Palm center offset in the hand bone's native local space (absorbs root/Armature scale).
    pub local_palm_offset: Vec3,
}

/// Strictly rigid orthonormal world-space attachment frame (metres, unit rotation, `scale = 1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SocketFrame {
    pub origin: Vec3,
    pub rotation: Quat,
}

impl SocketFrame {
    /// Applies a natural forward grip cant around the weapon's local `+X` axis (in degrees).
    #[must_use]
    pub fn with_grip_cant(self, grip_cant_deg: f32) -> Self {
        if grip_cant_deg.abs() <= 1e-5 || !grip_cant_deg.is_finite() {
            return self;
        }
        let cant = Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), grip_cant_deg.to_radians());
        Self {
            origin: self.origin,
            rotation: (self.rotation * cant).normalized(),
        }
    }

    /// World-space 4x4 weapon transform applying uniform `weapon_scale` without inheriting bone
    /// or character scale.
    #[must_use]
    pub fn matrix(&self, weapon_scale: f32) -> Mat4 {
        Transform {
            translation: self.origin,
            rotation: self.rotation,
            scale: Vec3::splat(weapon_scale),
        }
        .matrix()
    }

    /// Orthonormal world-space `(X_w, Y_w, Z_w)` weapon basis axes.
    #[must_use]
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        (
            self.rotation.rotate(Vec3::new(1.0, 0.0, 0.0)),
            self.rotation.rotate(Vec3::UP),
            self.rotation.rotate(Vec3::new(0.0, 0.0, 1.0)),
        )
    }
}

/// Bounded proportional weapon scale factor for a creature of height `height_m` metres
/// (`planning/battle-weapon-rigging-architecture.md`, Section 1.2).
#[must_use]
pub fn wielder_weapon_scale(height_m: f32) -> f32 {
    if !height_m.is_finite() || height_m <= 0.0 {
        return 1.0;
    }
    if height_m <= TINY_HEIGHT_MAX_M {
        return TINY_WEAPON_SCALE;
    }
    if height_m < SMALL_HEIGHT_MAX_M {
        return SMALL_WEAPON_SCALE;
    }
    if height_m <= MEDIUM_HEIGHT_MAX_M {
        return (height_m / REFERENCE_HEIGHT_M)
            .clamp(MEDIUM_WEAPON_SCALE_MIN, MEDIUM_WEAPON_SCALE_MAX);
    }
    (height_m / REFERENCE_HEIGHT_M).min(MAXIMUM_WEAPON_SCALE)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SocketBinding {
    pub(crate) bone: StandardBone,
    pub(crate) node: usize,
    pub(crate) local_offset: Vec3,
    pub(crate) canonical_rotation: Quat,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProfileSockets {
    pub(crate) bindings: [Option<SocketBinding>; SOCKET_COUNT],
    pub(crate) right_hand: HandMetric,
    pub(crate) left_hand: HandMetric,
}

impl ProfileSockets {
    pub(crate) fn evaluate_one(
        &self,
        socket: WeaponSocket,
        aligned: &[Quat; BONE_COUNT],
        worlds: &[Mat4],
        figure_placed: &Mat4,
        figure_rotation: Quat,
    ) -> Option<SocketFrame> {
        let binding = self.bindings[socket.index()]?;
        let bone_world = worlds.get(binding.node)?;
        let rig_point = bone_world.transform_point(binding.local_offset);
        let origin = figure_placed.transform_point(rig_point);
        let posed_world_rot = bone_world.rotation_quat();
        let standard_rot = posed_world_rot * aligned[binding.bone.index()].inverse();
        let rotation =
            (figure_rotation.normalized() * standard_rot * binding.canonical_rotation).normalized();
        Some(SocketFrame { origin, rotation })
    }
}

pub(crate) struct BindContext<'a> {
    pub(crate) rig: &'a Rig,
    pub(crate) convention: &'a Convention,
    pub(crate) nodes: &'a [Option<usize>; BONE_COUNT],
    pub(crate) aligned: &'a [Quat; BONE_COUNT],
    pub(crate) worlds: &'a [Mat4],
    pub(crate) rotations: &'a [Quat],
    pub(crate) hip_height_m: f32,
}

impl BindContext<'_> {
    fn bone_span(&self, from: StandardBone, to: StandardBone) -> Option<f32> {
        let from_node = self.nodes[from.index()]?;
        let to_node = self.nodes[to.index()]?;
        let length =
            (self.worlds[to_node].translation() - self.worlds[from_node].translation()).length();
        (length > 1e-4).then_some(length)
    }

    /// Converts a standard-T-pose offset vector into `node`'s native bind-pose local space so
    /// transforming by `worlds[node]` reproduces `standard_rot.rotate(std_offset)` regardless of
    /// bind pose swing (A-pose vs T-pose), bone roll, or Mixamo `0.01` Armature scale.
    fn std_offset_to_local(&self, std_offset: Vec3, bone: StandardBone, node: usize) -> Vec3 {
        let bind_std_rot = self.rotations[node] * self.aligned[bone.index()].inverse();
        let bind_offset = bind_std_rot.rotate(std_offset);
        self.worlds[node]
            .inverse_affine()
            .map_or(Vec3::ZERO, |inv| inv.transform_vector(bind_offset))
    }

    fn measure_hand(
        &self,
        hand_bone: StandardBone,
        forearm_bone: StandardBone,
        finger_sign: f32,
    ) -> HandMetric {
        let Some(hand_node) = self.nodes[hand_bone.index()] else {
            return HandMetric {
                tip_kind: HandTipKind::ForearmFallback,
                span_rig_units: 0.0,
                local_palm_offset: Vec3::ZERO,
            };
        };
        let forearm_span = self.bone_span(forearm_bone, hand_bone);
        let tips = self.convention.tip_names(hand_bone);
        let matched_tip = tips
            .iter()
            .enumerate()
            .find_map(|(index, name)| Some((index, self.rig.find(name)?)));

        let (tip_kind, span_rig_units) = match matched_tip {
            Some((tip_index, tip_node)) => {
                let tip_span = (self.worlds[tip_node].translation()
                    - self.worlds[hand_node].translation())
                .length()
                .max(1e-4);
                let kind = if tips.len() >= 2 {
                    if tip_index == 0 {
                        HandTipKind::Knuckle
                    } else {
                        HandTipKind::Fingertip
                    }
                } else if let Some(forearm) = forearm_span {
                    if tip_span < forearm * KNUCKLE_TO_FOREARM_THRESHOLD {
                        HandTipKind::Knuckle
                    } else {
                        HandTipKind::Fingertip
                    }
                } else {
                    HandTipKind::Fingertip
                };
                (kind, tip_span)
            }
            None => (
                HandTipKind::ForearmFallback,
                forearm_span.unwrap_or(0.24).max(1e-4),
            ),
        };

        let (along_factor, palm_factor) = match tip_kind {
            HandTipKind::Knuckle => (0.78, 0.24),
            HandTipKind::Fingertip => (0.42, 0.13),
            HandTipKind::ForearmFallback => (0.30, 0.09),
        };
        let std_offset = Vec3::new(
            finger_sign * along_factor * span_rig_units,
            -palm_factor * span_rig_units,
            0.0,
        );
        let local_palm_offset = self.std_offset_to_local(std_offset, hand_bone, hand_node);
        HandMetric {
            tip_kind,
            span_rig_units,
            local_palm_offset,
        }
    }
}

/// Precomputes all 7 socket bindings and both hand metrics once from the rig's bind pose.
pub(crate) fn build_profile_sockets(context: &BindContext<'_>) -> ProfileSockets {
    let right_hand =
        context.measure_hand(StandardBone::RightHand, StandardBone::RightLowerArm, -1.0);
    let left_hand = context.measure_hand(StandardBone::LeftHand, StandardBone::LeftLowerArm, 1.0);

    let left_forearm_len = context
        .bone_span(StandardBone::LeftLowerArm, StandardBone::LeftHand)
        .unwrap_or(0.24 * context.hip_height_m);

    let torso_bone = [
        StandardBone::UpperChest,
        StandardBone::Chest,
        StandardBone::Spine,
    ]
    .into_iter()
    .find(|bone| context.nodes[bone.index()].is_some());
    let torso_len = torso_bone
        .and_then(|bone| context.bone_span(StandardBone::Hips, bone))
        .unwrap_or(0.45 * context.hip_height_m);

    let mut bindings = [None; SOCKET_COUNT];

    if let Some(node) = context.nodes[StandardBone::RightHand.index()] {
        bindings[WeaponSocket::RightHand.index()] = Some(SocketBinding {
            bone: StandardBone::RightHand,
            node,
            local_offset: right_hand.local_palm_offset,
            canonical_rotation: canonical_socket_rotation(WeaponSocket::RightHand),
        });
    }
    if let Some(node) = context.nodes[StandardBone::LeftHand.index()] {
        bindings[WeaponSocket::LeftHand.index()] = Some(SocketBinding {
            bone: StandardBone::LeftHand,
            node,
            local_offset: left_hand.local_palm_offset,
            canonical_rotation: canonical_socket_rotation(WeaponSocket::LeftHand),
        });
    }
    if let Some(node) = context.nodes[StandardBone::LeftLowerArm.index()] {
        // Strapped on the back of the forearm (`+Y` in the palms-down standard T-pose, the
        // outer side once the arm hangs or comes up to guard): the board's inner face sits
        // `SHIELD_STANDOFF` forearm lengths off the bone, clear of a forearm's ~0.04 m radius.
        let std_offset = Vec3::new(
            0.5 * left_forearm_len,
            SHIELD_STANDOFF * left_forearm_len,
            0.0,
        );
        bindings[WeaponSocket::LeftForearm.index()] = Some(SocketBinding {
            bone: StandardBone::LeftLowerArm,
            node,
            local_offset: context.std_offset_to_local(std_offset, StandardBone::LeftLowerArm, node),
            canonical_rotation: canonical_socket_rotation(WeaponSocket::LeftForearm),
        });
    }
    if let Some(bone) = torso_bone
        && let Some(node) = context.nodes[bone.index()]
    {
        let back_diag_offset = Vec3::new(0.0, 0.12 * torso_len, -0.38 * torso_len);
        bindings[WeaponSocket::BackDiagonal.index()] = Some(SocketBinding {
            bone,
            node,
            local_offset: context.std_offset_to_local(back_diag_offset, bone, node),
            canonical_rotation: canonical_socket_rotation(WeaponSocket::BackDiagonal),
        });
        let back_center_offset = Vec3::new(0.0, 0.0, -0.42 * torso_len);
        bindings[WeaponSocket::BackCenter.index()] = Some(SocketBinding {
            bone,
            node,
            local_offset: context.std_offset_to_local(back_center_offset, bone, node),
            canonical_rotation: canonical_socket_rotation(WeaponSocket::BackCenter),
        });
    }
    if let Some(node) = context.nodes[StandardBone::Hips.index()] {
        let hip_height = context.hip_height_m;
        let left_hip_offset = Vec3::new(0.26 * hip_height, -0.04 * hip_height, 0.0);
        bindings[WeaponSocket::LeftHip.index()] = Some(SocketBinding {
            bone: StandardBone::Hips,
            node,
            local_offset: context.std_offset_to_local(left_hip_offset, StandardBone::Hips, node),
            canonical_rotation: canonical_socket_rotation(WeaponSocket::LeftHip),
        });
        let right_hip_offset = Vec3::new(-0.26 * hip_height, -0.04 * hip_height, 0.0);
        bindings[WeaponSocket::RightHip.index()] = Some(SocketBinding {
            bone: StandardBone::Hips,
            node,
            local_offset: context.std_offset_to_local(right_hip_offset, StandardBone::Hips, node),
            canonical_rotation: canonical_socket_rotation(WeaponSocket::RightHip),
        });
    }

    ProfileSockets {
        bindings,
        right_hand,
        left_hand,
    }
}

/// Canonical weapon basis `(X_w, Y_w, Z_w)` in the standard T-pose frame for each socket.
pub(crate) fn canonical_socket_rotation(socket: WeaponSocket) -> Quat {
    match socket {
        WeaponSocket::RightHand => Quat::from_basis(
            Vec3::new(0.0, -1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 0.0),
        ),
        WeaponSocket::LeftHand => Quat::from_basis(
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
        ),
        // The board's face (`+Z_w`) faces out of the back of the forearm, its height (`+Y_w`)
        // runs along the forearm toward the wrist.
        WeaponSocket::LeftForearm => Quat::from_basis(
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ),
        WeaponSocket::BackDiagonal => {
            let (sin, cos) = 32.0_f32.to_radians().sin_cos();
            Quat::from_basis(
                Vec3::new(cos, sin, 0.0),
                Vec3::new(sin, -cos, 0.0),
                Vec3::new(0.0, 0.0, -1.0),
            )
        }
        WeaponSocket::BackCenter => Quat::from_basis(
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::UP,
            Vec3::new(0.0, 0.0, -1.0),
        ),
        WeaponSocket::LeftHip => {
            let (sin, cos) = 28.0_f32.to_radians().sin_cos();
            Quat::from_basis(
                Vec3::new(0.0, -sin, cos),
                Vec3::new(0.0, -cos, -sin),
                Vec3::new(1.0, 0.0, 0.0),
            )
        }
        WeaponSocket::RightHip => {
            let (sin, cos) = 28.0_f32.to_radians().sin_cos();
            Quat::from_basis(
                Vec3::new(0.0, sin, -cos),
                Vec3::new(0.0, -cos, -sin),
                Vec3::new(-1.0, 0.0, 0.0),
            )
        }
    }
}
