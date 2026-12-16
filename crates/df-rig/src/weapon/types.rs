use serde::{Deserialize, Serialize};

use crate::socket::WeaponSocket;

/// Number of closed SRD 5.2.1 weapon, shield, and focus archetypes.
pub const WEAPON_CLASS_COUNT: usize = 12;

/// Closed set of SRD 5.2.1 weapon, shield, and spellcasting-focus geometry archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponClass {
    OneHandedBlade,
    TwoHandedBlade,
    OneHandedHafted,
    TwoHandedHafted,
    Polearm,
    Dagger,
    Bow,
    Crossbow,
    Staff,
    Wand,
    Shield,
    Thrown,
}

impl WeaponClass {
    /// Every canonical weapon class in declaration order.
    pub const ALL: [Self; WEAPON_CLASS_COUNT] = [
        Self::OneHandedBlade,
        Self::TwoHandedBlade,
        Self::OneHandedHafted,
        Self::TwoHandedHafted,
        Self::Polearm,
        Self::Dagger,
        Self::Bow,
        Self::Crossbow,
        Self::Staff,
        Self::Wand,
        Self::Shield,
        Self::Thrown,
    ];

    /// Closed snake_case key matching serde serialization.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::OneHandedBlade => "one_handed_blade",
            Self::TwoHandedBlade => "two_handed_blade",
            Self::OneHandedHafted => "one_handed_hafted",
            Self::TwoHandedHafted => "two_handed_hafted",
            Self::Polearm => "polearm",
            Self::Dagger => "dagger",
            Self::Bow => "bow",
            Self::Crossbow => "crossbow",
            Self::Staff => "staff",
            Self::Wand => "wand",
            Self::Shield => "shield",
            Self::Thrown => "thrown",
        }
    }

    /// Parses a closed weapon class key.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.key() == key)
    }

    /// Representative SRD 5.2.1 canonical length in metres.
    #[must_use]
    pub const fn default_length_m(self) -> f32 {
        match self {
            Self::OneHandedBlade => 1.00,
            Self::TwoHandedBlade => 1.42,
            Self::OneHandedHafted => 0.76,
            Self::TwoHandedHafted => 1.35,
            Self::Polearm => 2.15,
            Self::Dagger => 0.36,
            Self::Bow => 1.68,
            Self::Crossbow => 0.78,
            Self::Staff => 1.75,
            Self::Wand => 0.38,
            Self::Shield => 0.76,
            Self::Thrown => 1.50,
        }
    }

    /// Default active socket when wielded in combat.
    #[must_use]
    pub const fn default_active_socket(self) -> WeaponSocket {
        match self {
            Self::Bow => WeaponSocket::LeftHand,
            Self::Shield => WeaponSocket::LeftForearm,
            Self::OneHandedBlade
            | Self::TwoHandedBlade
            | Self::OneHandedHafted
            | Self::TwoHandedHafted
            | Self::Polearm
            | Self::Dagger
            | Self::Crossbow
            | Self::Staff
            | Self::Wand
            | Self::Thrown => WeaponSocket::RightHand,
        }
    }

    /// Default stow socket when carried inactive.
    #[must_use]
    pub const fn default_stow_socket(self) -> WeaponSocket {
        match self {
            Self::OneHandedBlade | Self::OneHandedHafted | Self::Thrown => WeaponSocket::LeftHip,
            Self::TwoHandedBlade
            | Self::TwoHandedHafted
            | Self::Polearm
            | Self::Crossbow
            | Self::Staff => WeaponSocket::BackDiagonal,
            Self::Dagger | Self::Wand => WeaponSocket::RightHip,
            Self::Bow | Self::Shield => WeaponSocket::BackCenter,
        }
    }

    /// Natural forward grip cant around local `+X_w` in degrees.
    #[must_use]
    pub const fn grip_cant_deg(self) -> f32 {
        match self {
            Self::OneHandedBlade => 14.0,
            Self::TwoHandedBlade => 12.0,
            Self::Polearm => 18.0,
            Self::Dagger => 10.0,
            Self::Staff => 6.0,
            Self::Wand => 22.0,
            Self::Thrown => 8.0,
            Self::OneHandedHafted
            | Self::TwoHandedHafted
            | Self::Bow
            | Self::Crossbow
            | Self::Shield => 0.0,
        }
    }

    /// Normalized `[s_min, s_max]` band along primary length the main hand's centre is sought
    /// in, or `None` for flat shields anchored at their inner back face. A polearm's band starts
    /// low enough for a blade that takes the upper half of the shaft (a glaive).
    #[must_use]
    pub const fn grip_search_band(self) -> Option<(f32, f32)> {
        match self {
            Self::OneHandedBlade | Self::Dagger | Self::Thrown => Some((0.06, 0.26)),
            Self::TwoHandedBlade => Some((0.12, 0.28)),
            Self::OneHandedHafted => Some((0.10, 0.36)),
            Self::TwoHandedHafted => Some((0.42, 0.66)),
            Self::Polearm => Some((0.26, 0.66)),
            Self::Bow => Some((0.44, 0.56)),
            Self::Staff => Some((0.44, 0.58)),
            Self::Wand => Some((0.06, 0.24)),
            Self::Crossbow => Some((0.18, 0.40)),
            Self::Shield => None,
        }
    }

    /// Default signed secondary off-hand grip offset along `+Y` (or `+Z` for `Crossbow`), in
    /// metres: toward the butt (negative) for hafted weapons, polearms and staves, below the main
    /// hand toward the pommel for a two-handed blade, forward under the stock for a crossbow.
    /// A baked weapon's own offset is the handle-like stretch nearest this one
    /// ([`WeaponMeta::secondary_grip_m`]).
    #[must_use]
    pub const fn default_secondary_grip_m(self) -> Option<f32> {
        match self {
            Self::TwoHandedBlade => Some(-0.18),
            Self::TwoHandedHafted => Some(-0.36),
            Self::Polearm => Some(-0.55),
            Self::Crossbow => Some(0.22),
            Self::Staff => Some(-0.42),
            Self::OneHandedBlade
            | Self::OneHandedHafted
            | Self::Dagger
            | Self::Bow
            | Self::Wand
            | Self::Shield
            | Self::Thrown => None,
        }
    }

    /// Whether the off hand only steadies this class while the clip already holds it in both
    /// hands (a crossbow's stock), rather than always taking its off-hand grip.
    #[must_use]
    pub const fn clamp_offhand_ik(self) -> bool {
        matches!(self, Self::Crossbow)
    }
}

/// Deterministic sidecar metadata emitted alongside a normalized weapon GLB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponMeta {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub class: WeaponClass,
    pub length_m: f32,
    /// Primary grip in baked mesh space (always `[0.0, 0.0, 0.0]` after normalization).
    pub primary_grip_m: [f32; 3],
    /// Signed offset along weapon `+Y` (or `+Z` for `Crossbow`) where the off-hand grips: on
    /// the handle, a hand's width or more from the main hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_grip_m: Option<f32>,
    /// Half thickness of the handle where the main hand closes on it, `[across X, across Z]`
    /// (across `Y` for a `Crossbow`, whose long axis is `Z`), in metres: the middle value over
    /// the hand's width, without parts that stand off the handle (a knuckle bow, a trigger
    /// guard). `None` for a `Shield` and for a manifest written before handles were measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_handle_half_m: Option<[f32; 2]>,
    /// The same at [`Self::secondary_grip_m`]; `None` when there is no off-hand grip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_handle_half_m: Option<[f32; 2]>,
    /// How far the handle runs from the primary grip, `[toward the butt, toward the tip]` along
    /// the long axis, in metres (both positive): the stretch that stays handle-like, so a hand's
    /// centre can slide to within half a hand of either end. `None` as for
    /// [`Self::primary_handle_half_m`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_run_m: Option<[f32; 2]>,
    /// Blade tip, weapon head impact center, staff finial, or crossbow/bow muzzle in mesh space.
    pub tip_offset_m: [f32; 3],
    /// Start of the cutting edge (just above crossguard / beard of axe) for VFX blade ribbons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blade_base_m: Option<[f32; 3]>,
    /// Upper bow limb string nock tip in mesh space (`Bow` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_top_m: Option<[f32; 3]>,
    /// Lower bow limb string nock tip in mesh space (`Bow` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_bottom_m: Option<[f32; 3]>,
    /// Resting bowstring nock point in mesh space (`Bow` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bowstring_nock_m: Option<[f32; 3]>,
    /// Natural grip cant angle around `X_w` in degrees.
    #[serde(default)]
    pub grip_cant_deg: f32,
    /// Whether the off hand only steadies the weapon while the clip already holds it in both
    /// hands ([`WeaponClass::clamp_offhand_ik`]).
    #[serde(default)]
    pub clamp_offhand_ik: bool,
    pub default_active_socket: WeaponSocket,
    pub default_stow_socket: WeaponSocket,
}

/// What the grips of a baked weapon sit on, read from its mesh
/// ([`measure_weapon_handle`](super::measure_weapon_handle)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandleFit {
    /// Whether the main hand closes on a handle-like stretch: a hand's width no thicker than
    /// the weapon's handle allows, inside the mesh. `false` for a class with no handle.
    pub primary_on_handle: bool,
    /// The same for the off hand; `None` when the weapon has no off-hand grip.
    pub secondary_on_handle: Option<bool>,
    /// The mesh's own [`WeaponMeta::primary_handle_half_m`].
    pub primary_handle_half_m: Option<[f32; 2]>,
    /// The mesh's own [`WeaponMeta::secondary_handle_half_m`].
    pub secondary_handle_half_m: Option<[f32; 2]>,
    /// The mesh's own [`WeaponMeta::handle_run_m`].
    pub handle_run_m: Option<[f32; 2]>,
}
