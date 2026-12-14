//! Pure-Rust auto-grip weapon normalization (`planning/battle-weapon-rigging-architecture.md`,
//! Sections 2 & 3). Aligns arbitrary static weapon, shield, or focus GLBs to a single canonical
//! coordinate contract (grip at `(0, 0, 0)`, `+Y` shaft/blade, `+Z` cutting edge/front, real-world
//! SRD metres) using triangle-area-weighted 3x3 cyclic Jacobi PCA, deterministic 64-slice sign
//! disambiguation, an archetype-banded handle finder, and 4-byte-aligned GLB baking.
//!
//! The grip is found on the weapon's thickness profile (the cross-section's exact extent across
//! `X` and the other cross axis in each slice): a hand closes on a handle-like hand-wide stretch
//! of the class's grip band, as thin and as near where the class holds a weapon as the mesh
//! allows, clear of the head or guard, and [`WeaponMeta`] says how thick the handle is there. It
//! only measures; fitting a handle to a hand is the drawing side's.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::{GlbCause, RigError, WeaponCause};
use crate::glb::{self, FLOAT, UNSIGNED_INT};
use crate::math::{Quat, Vec3};
use crate::rig::{Picture, PictureKind, RigidMesh};
use crate::socket::WeaponSocket;

/// Number of closed SRD 5.2.1 weapon, shield, and focus archetypes.
pub const WEAPON_CLASS_COUNT: usize = 12;

/// Number of uniform cross-sectional slices along the weapon's primary axis.
const SLICE_COUNT: usize = 64;
/// Number of cyclic Jacobi sweeps for 3x3 symmetric eigen-decomposition.
const JACOBI_SWEEPS: usize = 10;
/// Maximum edge subdivision steps per triangle when rasterizing sparse meshes into slices.
const MAX_EDGE_SUBDIVISIONS: usize = 16;
/// Allowed range for `target_length_m` (metres).
const MINIMUM_TARGET_LENGTH_M: f32 = 0.05;
const MAXIMUM_TARGET_LENGTH_M: f32 = 20.0;
/// Length of handle one closed hand takes, in metres at weapon scale 1.
const HAND_WIDTH_M: f32 = 0.10;
/// Most of a weapon's length one hand takes: a wand, dart or other weapon shorter than
/// `HAND_WIDTH_M / HAND_MOST_LENGTH_SHARE` is held on a stretch this share of it.
const HAND_MOST_LENGTH_SHARE: f32 = 0.22;
/// A stretch is handle-like when it is no thicker than this many times the thinnest hand-wide
/// stretch in the class's grip band (a haft's wrap and ferrules pass, a head or guard does not).
const HANDLE_SLACK: f32 = 1.6;
/// What thickness costs when the main hand's place is chosen among handle-like stretches: one
/// twice as thick as the thinnest counts as this share of the weapon's length further from
/// where the hand is wanted, so a hand settles beside a collar or langets, not on them.
const GRIP_THICKNESS_WEIGHT: f32 = 0.25;
/// Most `X` against the other cross axis (either way) of a roughly round handle section.
const HANDLE_ROUND_RATIO: f32 = 2.0;
/// Open gap, in metres at weapon scale 1, between a handle and a part standing off it (a knuckle
/// bow, a trigger guard): parts further apart than this are not one section.
const GUARD_GAP_M: f32 = 0.006;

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

/// Normalizes an arbitrary static weapon, shield, or focus GLB into canonical grip-origin metres,
/// baking the alignment, origin translation, and scale into a 4-byte-aligned GLB alongside its
/// [`WeaponMeta`].
pub fn normalize_weapon_glb(
    bytes: &[u8],
    class: WeaponClass,
    target_length_m: f32,
) -> Result<(Vec<u8>, WeaponMeta), RigError> {
    if !target_length_m.is_finite()
        || !(MINIMUM_TARGET_LENGTH_M..=MAXIMUM_TARGET_LENGTH_M).contains(&target_length_m)
    {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::InvalidTargetLength,
        });
    }
    let mut mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }

    let pca = area_weighted_pca(&mesh.positions, &mesh.indices)?;
    let (e_x, e_y, e_z) = assign_provisional_axes(class, &pca);
    // Rotation mapping input world coordinates into provisional weapon space:
    // input vector e_x -> +X, e_y -> +Y, e_z -> +Z.
    let mut rotation = Quat::from_basis(e_x, e_y, e_z).inverse().normalized();

    let mut provisional = rotate_positions(&mesh.positions, rotation);
    let mut profile = build_slice_profile(&provisional, &mesh.indices, class)?;

    if needs_primary_flip(class, &profile, rotation) {
        let flip = match class {
            WeaponClass::Crossbow => Quat::from_axis_angle(Vec3::UP, std::f32::consts::PI),
            _ => Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), std::f32::consts::PI),
        };
        rotation = (flip * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    if class == WeaponClass::Crossbow && rotation.rotate(Vec3::UP).y < 0.0 {
        let roll = Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), std::f32::consts::PI);
        rotation = (roll * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    if needs_front_flip(class, &profile, &provisional, rotation) {
        let flip = Quat::from_axis_angle(Vec3::UP, std::f32::consts::PI);
        rotation = (flip * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    let raw_length = profile.primary_max - profile.primary_min;
    if !raw_length.is_finite() || raw_length <= 1e-6 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::DegenerateExtent,
        });
    }
    let scale = target_length_m / raw_length;
    let grip_provisional = find_grip_origin(class, &profile, &provisional, target_length_m);

    for (slot, point) in mesh.positions.iter_mut().zip(provisional.iter()) {
        let baked = (*point - grip_provisional) * scale;
        *slot = baked.to_array();
    }
    for normal in &mut mesh.normals {
        let rotated = rotation.rotate(Vec3::from_array(*normal));
        *normal = rotated.normalized().unwrap_or(Vec3::UP).to_array();
    }
    for tangent in &mut mesh.tangents {
        let axis = Vec3::new(tangent[0], tangent[1], tangent[2]);
        if axis.length() > 1e-6 {
            let rotated = rotation.rotate(axis).normalized().unwrap_or(Vec3::ZERO);
            *tangent = [rotated.x, rotated.y, rotated.z, tangent[3]];
        }
    }

    let baked_vecs: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let baked_profile = build_slice_profile(&baked_vecs, &mesh.indices, class)?;
    let meta = build_weapon_meta(class, target_length_m, &baked_vecs, &baked_profile);
    let packed = pack_rigid_mesh_glb(&mesh)?;
    Ok((packed, meta))
}

/// Finds the grip again on a weapon GLB that already obeys the canonical axes and is in metres
/// (a [`normalize_weapon_glb`] result turned by hand, or a baked weapon whose raw source is
/// gone): moves the primary grip onto the handle at the origin and measures its [`WeaponMeta`]
/// anew. Its length along the long axis is kept as it is.
pub fn regrip_weapon_glb(
    bytes: &[u8],
    class: WeaponClass,
) -> Result<(Vec<u8>, WeaponMeta), RigError> {
    let mut mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }
    let points: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let profile = build_slice_profile(&points, &mesh.indices, class)?;
    let length_m = profile.extent();
    let grip = find_grip_origin(class, &profile, &points, length_m);
    let baked: Vec<Vec3> = points.iter().map(|point| *point - grip).collect();
    for (slot, point) in mesh.positions.iter_mut().zip(baked.iter()) {
        *slot = point.to_array();
    }
    let baked_profile = build_slice_profile(&baked, &mesh.indices, class)?;
    let meta = build_weapon_meta(class, length_m, &baked, &baked_profile);
    let packed = pack_rigid_mesh_glb(&mesh)?;
    Ok((packed, meta))
}

/// What the grips of a baked weapon sit on, read from its mesh ([`measure_weapon_handle`]).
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

/// Measures the handle of a baked weapon GLB (canonical axes, metres) at the grips `meta` gives
/// it, without moving anything: whether each hand closes on a handle-like stretch and the
/// handle sizes there. A decimated or hand-edited mesh is checked against its manifest with it.
pub fn measure_weapon_handle(bytes: &[u8], meta: &WeaponMeta) -> Result<HandleFit, RigError> {
    let mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }
    let points: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let class = meta.class;
    let profile = build_slice_profile(&points, &mesh.indices, class)?;
    let Some(handle) = Handle::new(class, &profile, profile.extent()) else {
        return Ok(HandleFit {
            primary_on_handle: false,
            secondary_on_handle: None,
            primary_handle_half_m: None,
            secondary_handle_half_m: None,
            handle_run_m: None,
        });
    };
    let primary = profile.bin_at(primary_coord(Vec3::from_array(meta.primary_grip_m), class));
    let secondary = meta
        .secondary_grip_m
        .map(|offset_m| profile.bin_at(profile.slice_primary(primary) + offset_m));
    Ok(HandleFit {
        primary_on_handle: handle.is_on_handle(primary),
        secondary_on_handle: secondary.map(|bin| handle.is_on_handle(bin)),
        primary_handle_half_m: handle.handle_half_m(primary, 1.0),
        secondary_handle_half_m: secondary.and_then(|bin| handle.handle_half_m(bin, 1.0)),
        handle_run_m: handle.run(primary),
    })
}

struct PcaResult {
    eigenvalues: [f64; 3],
    eigenvectors: [Vec3; 3],
}

fn area_weighted_pca(positions: &[[f32; 3]], indices: &[u32]) -> Result<PcaResult, RigError> {
    let mut total_area = 0.0_f64;
    let mut weighted_sum = [0.0_f64; 3];
    for triangle in indices.as_chunks::<3>().0 {
        let p0 = to_f64(positions[triangle[0] as usize]);
        let p1 = to_f64(positions[triangle[1] as usize]);
        let p2 = to_f64(positions[triangle[2] as usize]);
        let area = triangle_area_f64(p0, p1, p2);
        if area > 1e-18 {
            total_area += area;
            for axis in 0..3 {
                weighted_sum[axis] += area * (p0[axis] + p1[axis] + p2[axis]) / 3.0;
            }
        }
    }

    let mean = if total_area > 1e-18 {
        [
            weighted_sum[0] / total_area,
            weighted_sum[1] / total_area,
            weighted_sum[2] / total_area,
        ]
    } else {
        let count = positions.len() as f64;
        let mut sum = [0.0_f64; 3];
        for vertex in positions {
            sum[0] += f64::from(vertex[0]);
            sum[1] += f64::from(vertex[1]);
            sum[2] += f64::from(vertex[2]);
        }
        [sum[0] / count, sum[1] / count, sum[2] / count]
    };

    let mut cov = [[0.0_f64; 3]; 3];
    if total_area > 1e-18 {
        // Exact surface integral over each triangle:
        // (A / 12) * (9 * c*c^T + p0*p0^T + p1*p1^T + p2*p2^T), invariant to tessellation density.
        for triangle in indices.as_chunks::<3>().0 {
            let p0 = sub_f64(to_f64(positions[triangle[0] as usize]), mean);
            let p1 = sub_f64(to_f64(positions[triangle[1] as usize]), mean);
            let p2 = sub_f64(to_f64(positions[triangle[2] as usize]), mean);
            let area = triangle_area_f64(p0, p1, p2);
            if area <= 1e-18 {
                continue;
            }
            let c = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            let weight = area / 12.0;
            for r in 0..3 {
                for col in r..3 {
                    let term =
                        9.0 * c[r] * c[col] + p0[r] * p0[col] + p1[r] * p1[col] + p2[r] * p2[col];
                    cov[r][col] += weight * term;
                }
            }
        }
    } else {
        for vertex in positions {
            let d = sub_f64(to_f64(*vertex), mean);
            for r in 0..3 {
                for col in r..3 {
                    cov[r][col] += d[r] * d[col];
                }
            }
        }
    }
    cov[1][0] = cov[0][1];
    cov[2][0] = cov[0][2];
    cov[2][1] = cov[1][2];

    let trace = cov[0][0] + cov[1][1] + cov[2][2];
    if !trace.is_finite() || trace <= 1e-18 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::DegenerateExtent,
        });
    }
    Ok(cyclic_jacobi_3x3(cov))
}

fn cyclic_jacobi_3x3(mut a: [[f64; 3]; 3]) -> PcaResult {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..JACOBI_SWEEPS {
        for (p, q) in [(0usize, 1usize), (0, 2), (1, 2)] {
            let apq = a[p][q];
            if apq.abs() <= 1e-15 {
                continue;
            }
            let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
            let t = if tau >= 0.0 {
                1.0 / (tau + (1.0 + tau * tau).sqrt())
            } else {
                -1.0 / (-tau + (1.0 + tau * tau).sqrt())
            };
            let c = 1.0 / (1.0 + t * t).sqrt();
            let s = t * c;
            let app = a[p][p];
            let aqq = a[q][q];
            a[p][p] = c * c * app - 2.0 * s * c * apq + s * s * aqq;
            a[q][q] = s * s * app + 2.0 * s * c * apq + c * c * aqq;
            a[p][q] = 0.0;
            a[q][p] = 0.0;
            let r = 3 - p - q;
            let arp = a[r][p];
            let arq = a[r][q];
            a[r][p] = c * arp - s * arq;
            a[p][r] = a[r][p];
            a[r][q] = s * arp + c * arq;
            a[q][r] = a[r][q];
            for row in &mut v {
                let vp = row[p];
                let vq = row[q];
                row[p] = c * vp - s * vq;
                row[q] = s * vp + c * vq;
            }
        }
    }
    let mut order = [0usize, 1, 2];
    order.sort_by(|&lhs, &rhs| a[rhs][rhs].total_cmp(&a[lhs][lhs]));
    let eigenvalues = order.map(|idx| a[idx][idx]);
    let eigenvectors = order.map(|idx| {
        Vec3::new(v[0][idx] as f32, v[1][idx] as f32, v[2][idx] as f32)
            .normalized()
            .unwrap_or(Vec3::UP)
    });
    PcaResult {
        eigenvalues,
        eigenvectors,
    }
}

fn assign_provisional_axes(class: WeaponClass, pca: &PcaResult) -> (Vec3, Vec3, Vec3) {
    let [v0, v1, v2] = pca.eigenvectors;
    match class {
        WeaponClass::Shield => {
            let mut e_z = v2;
            if e_z.z < -1e-3 {
                e_z = -e_z;
            }
            let is_round =
                pca.eigenvalues[1] > 1e-12 && (pca.eigenvalues[0] / pca.eigenvalues[1]) < 1.12;
            let mut e_y = if is_round {
                (Vec3::UP - e_z * Vec3::UP.dot(e_z))
                    .normalized()
                    .unwrap_or(v0)
            } else {
                v0
            };
            if e_y.y < -1e-3 {
                e_y = -e_y;
            }
            let e_x = e_y
                .cross(e_z)
                .normalized()
                .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
            let e_y = e_z.cross(e_x).normalized().unwrap_or(Vec3::UP);
            (e_x, e_y, e_z)
        }
        WeaponClass::Crossbow => {
            let e_z = v0;
            let e_x = v1;
            let e_y = e_z.cross(e_x).normalized().unwrap_or(Vec3::UP);
            let e_x = e_y
                .cross(e_z)
                .normalized()
                .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
            (e_x, e_y, e_z)
        }
        _ => {
            let e_y = v0;
            let e_z = v1;
            let e_x = e_y
                .cross(e_z)
                .normalized()
                .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
            let e_z = e_x
                .cross(e_y)
                .normalized()
                .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
            (e_x, e_y, e_z)
        }
    }
}

fn rotate_positions(positions: &[[f32; 3]], rotation: Quat) -> Vec<Vec3> {
    positions
        .iter()
        .map(|pos| rotation.rotate(Vec3::from_array(*pos)))
        .collect()
}

struct SliceProfile {
    primary_min: f32,
    primary_max: f32,
    r_smooth: [f32; SLICE_COUNT],
    w_x: [f32; SLICE_COUNT],
    w_z: [f32; SLICE_COUNT],
    c_x: [f32; SLICE_COUNT],
    c_y: [f32; SLICE_COUNT],
    c_z: [f32; SLICE_COUNT],
    /// Per slice, the `[low, high]` stretch across `X` of every triangle's part inside it.
    spans_x: Vec<Vec<[f32; 2]>>,
    /// The same across the other cross axis ([`cross_coords`]).
    spans_c: Vec<Vec<[f32; 2]>>,
}

impl SliceProfile {
    fn slice_primary(&self, bin: usize) -> f32 {
        let t = (bin as f32 + 0.5) / SLICE_COUNT as f32;
        self.primary_min + t * (self.primary_max - self.primary_min)
    }

    fn extent(&self) -> f32 {
        self.primary_max - self.primary_min
    }

    fn slice_length(&self) -> f32 {
        self.extent() / SLICE_COUNT as f32
    }

    /// The slice holding primary coordinate `along`.
    fn bin_at(&self, along: f32) -> usize {
        let share = ((along - self.primary_min) / self.extent()).clamp(0.0, 1.0);
        ((share * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
    }

    /// The thickness profile: each slice's section, whole and as its core, parts further apart
    /// than `gap` (profile units) counting as separate.
    fn sections(&self, gap: f32) -> Sections {
        let mut whole = [None; SLICE_COUNT];
        let mut core = [None; SLICE_COUNT];
        for bin in 0..SLICE_COUNT {
            let (spans_x, spans_c) = (&self.spans_x[bin], &self.spans_c[bin]);
            let (Some((whole_x, _)), Some((whole_c, shadow_c))) =
                (merged_extents(spans_x, gap), merged_extents(spans_c, gap))
            else {
                continue;
            };
            whole[bin] = Some(Section {
                x: whole_x,
                c: whole_c,
            });
            // A part standing off the handle can bridge its shadow on one axis and not on the
            // other, so each axis's core is taken among the parts that lie in the other's.
            let beside = |spans: &[[f32; 2]], others: &[[f32; 2]], run: [f32; 2]| {
                let kept: Vec<[f32; 2]> = spans
                    .iter()
                    .zip(others)
                    .filter(|(_, other)| other[0] <= run[1] + gap && other[1] >= run[0] - gap)
                    .map(|(span, _)| *span)
                    .collect();
                merged_extents(&kept, gap).map(|(_, core)| core)
            };
            let Some(core_x) = beside(spans_x, spans_c, shadow_c) else {
                continue;
            };
            let Some(core_c) = beside(spans_c, spans_x, core_x) else {
                continue;
            };
            core[bin] = Some(Section {
                x: core_x,
                c: core_c,
            });
        }
        Sections {
            slice_length: self.slice_length(),
            whole,
            core,
        }
    }
}

/// One slice's cross-section: its `[low, high]` extent across `X` and across the other cross
/// axis ([`cross_coords`]).
#[derive(Debug, Clone, Copy)]
struct Section {
    x: [f32; 2],
    c: [f32; 2],
}

impl Section {
    fn widths(self) -> [f32; 2] {
        [self.x[1] - self.x[0], self.c[1] - self.c[0]]
    }

    fn centre(self) -> [f32; 2] {
        [0.5 * (self.x[0] + self.x[1]), 0.5 * (self.c[0] + self.c[1])]
    }

    /// What a hand has to close around: the wider of the two extents.
    fn thickness(self) -> f32 {
        let [across_x, across_c] = self.widths();
        across_x.max(across_c)
    }
}

/// A weapon's thickness profile: the section of each of its [`SLICE_COUNT`] slices (`None` where
/// a slice cuts nothing).
struct Sections {
    slice_length: f32,
    /// Everything the slice cuts.
    whole: [Option<Section>; SLICE_COUNT],
    /// The widest part of the slice's shadow on each cross axis with no open gap in it: the
    /// handle itself where a knuckle bow or trigger guard stands off it.
    core: [Option<Section>; SLICE_COUNT],
}

/// The `(whole, core)` extents of a set of `[low, high]` stretches: all of them, and the widest
/// run of them with no gap wider than `gap`.
fn merged_extents(stretches: &[[f32; 2]], gap: f32) -> Option<([f32; 2], [f32; 2])> {
    let mut sorted = stretches.to_vec();
    sorted.sort_by(|lhs, rhs| lhs[0].total_cmp(&rhs[0]));
    let mut run = *sorted.first()?;
    let whole_low = run[0];
    let mut whole_high = run[1];
    let mut core = run;
    for stretch in &sorted[1..] {
        if stretch[0] <= run[1] + gap {
            run[1] = run[1].max(stretch[1]);
        } else {
            run = *stretch;
        }
        if run[1] - run[0] > core[1] - core[0] {
            core = run;
        }
        whole_high = whole_high.max(stretch[1]);
    }
    Some(([whole_low, whole_high], core))
}

fn primary_coord(point: Vec3, class: WeaponClass) -> f32 {
    if class == WeaponClass::Crossbow {
        point.z
    } else {
        point.y
    }
}

/// A point's two coordinates across the long axis: `(x, z)`, or `(x, y)` for a `Crossbow`.
fn cross_coords(point: Vec3, class: WeaponClass) -> (f32, f32) {
    if class == WeaponClass::Crossbow {
        (point.x, point.y)
    } else {
        (point.x, point.z)
    }
}

fn build_slice_profile(
    points: &[Vec3],
    indices: &[u32],
    class: WeaponClass,
) -> Result<SliceProfile, RigError> {
    let mut p_min = f32::INFINITY;
    let mut p_max = f32::NEG_INFINITY;
    for &pt in points {
        let coord = primary_coord(pt, class);
        p_min = p_min.min(coord);
        p_max = p_max.max(coord);
    }
    let span = p_max - p_min;
    if !span.is_finite() || span <= 1e-6 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::DegenerateExtent,
        });
    }

    let mut bins: Vec<Vec<Vec3>> = (0..SLICE_COUNT).map(|_| Vec::new()).collect();
    let mut push_sample = |pt: Vec3| {
        let s = ((primary_coord(pt, class) - p_min) / span).clamp(0.0, 1.0);
        let idx = ((s * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1);
        bins[idx].push(pt);
    };

    for &pt in points {
        push_sample(pt);
    }
    let mut spans_x: Vec<Vec<[f32; 2]>> = vec![Vec::new(); SLICE_COUNT];
    let mut spans_c: Vec<Vec<[f32; 2]>> = vec![Vec::new(); SLICE_COUNT];
    // Sample edges of triangles that span multiple slices so sparse synthetic meshes fill bins.
    for tri in indices.as_chunks::<3>().0 {
        let verts = [
            points[tri[0] as usize],
            points[tri[1] as usize],
            points[tri[2] as usize],
        ];
        let along = verts.map(|vert| primary_coord(vert, class));
        let slice_of = |coord: f32| {
            let share = ((coord - p_min) / span).clamp(0.0, 1.0);
            ((share * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
        };
        let first = slice_of(along[0].min(along[1]).min(along[2]));
        let last = slice_of(along[0].max(along[1]).max(along[2]));
        for bin in first..=last {
            // The triangle's part inside the slice is convex, so its extent is that of its
            // corners: the triangle's own inside the slice and its edges' cuts by the two faces.
            let floor = p_min + span * bin as f32 / SLICE_COUNT as f32;
            let ceiling = if bin + 1 == SLICE_COUNT {
                p_max
            } else {
                p_min + span * (bin + 1) as f32 / SLICE_COUNT as f32
            };
            let mut across_x = [f32::INFINITY, f32::NEG_INFINITY];
            let mut across_c = [f32::INFINITY, f32::NEG_INFINITY];
            let mut take = |corner: Vec3| {
                let (x, c) = cross_coords(corner, class);
                across_x = [across_x[0].min(x), across_x[1].max(x)];
                across_c = [across_c[0].min(c), across_c[1].max(c)];
            };
            for start in 0..3 {
                let end = (start + 1) % 3;
                if along[start] >= floor && along[start] <= ceiling {
                    take(verts[start]);
                }
                for face in [floor, ceiling] {
                    let (before, after) = (along[start] - face, along[end] - face);
                    if before * after < 0.0 {
                        take(verts[start].lerp(verts[end], before / (before - after)));
                    }
                }
            }
            if across_x[0] <= across_x[1] {
                spans_x[bin].push(across_x);
                spans_c[bin].push(across_c);
            }
        }
        for (a, b) in [
            (verts[0], verts[1]),
            (verts[1], verts[2]),
            (verts[2], verts[0]),
        ] {
            let delta = (primary_coord(b, class) - primary_coord(a, class)).abs();
            let steps = ((delta / span) * SLICE_COUNT as f32).ceil() as usize;
            if steps > 1 {
                let capped = steps.min(MAX_EDGE_SUBDIVISIONS);
                for step in 1..capped {
                    let t = step as f32 / capped as f32;
                    push_sample(a.lerp(b, t));
                }
            }
        }
    }

    let mut r_raw = [0.0_f32; SLICE_COUNT];
    let mut w_x = [0.0_f32; SLICE_COUNT];
    let mut w_z = [0.0_f32; SLICE_COUNT];
    let mut c_x = [0.0_f32; SLICE_COUNT];
    let mut c_y = [0.0_f32; SLICE_COUNT];
    let mut c_z = [0.0_f32; SLICE_COUNT];
    let mut populated = [false; SLICE_COUNT];

    for i in 0..SLICE_COUNT {
        let bin = &bins[i];
        if bin.is_empty() {
            continue;
        }
        populated[i] = true;
        let inv_n = 1.0 / bin.len() as f32;
        let mut sx = 0.0_f32;
        let mut sy = 0.0_f32;
        let mut sz = 0.0_f32;
        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
        for &pt in bin {
            sx += pt.x;
            sy += pt.y;
            sz += pt.z;
            min_x = min_x.min(pt.x);
            max_x = max_x.max(pt.x);
            min_z = min_z.min(pt.z);
            max_z = max_z.max(pt.z);
        }
        c_x[i] = sx * inv_n;
        c_y[i] = sy * inv_n;
        c_z[i] = sz * inv_n;
        w_x[i] = max_x - min_x;
        w_z[i] = max_z - min_z;
        let mut radii: Vec<f32> = bin
            .iter()
            .map(|pt| {
                if class == WeaponClass::Crossbow {
                    let dx = pt.x - c_x[i];
                    let dy = pt.y - c_y[i];
                    (dx * dx + dy * dy).sqrt()
                } else {
                    let dx = pt.x - c_x[i];
                    let dz = pt.z - c_z[i];
                    (dx * dx + dz * dz).sqrt()
                }
            })
            .collect();
        radii.sort_by(f32::total_cmp);
        let p95_idx = ((radii.len() - 1) * 95) / 100;
        r_raw[i] = radii[p95_idx];
    }

    interpolate_empty_slices(
        &populated, &mut r_raw, &mut w_x, &mut w_z, &mut c_x, &mut c_y, &mut c_z,
    );

    let mut r_smooth = [0.0_f32; SLICE_COUNT];
    for i in 0..SLICE_COUNT {
        let prev = r_raw[i.saturating_sub(1)];
        let curr = r_raw[i];
        let next = r_raw[(i + 1).min(SLICE_COUNT - 1)];
        r_smooth[i] = 0.25 * prev + 0.5 * curr + 0.25 * next;
    }

    Ok(SliceProfile {
        primary_min: p_min,
        primary_max: p_max,
        r_smooth,
        w_x,
        w_z,
        c_x,
        c_y,
        c_z,
        spans_x,
        spans_c,
    })
}

fn interpolate_empty_slices(
    populated: &[bool; SLICE_COUNT],
    r_raw: &mut [f32; SLICE_COUNT],
    w_x: &mut [f32; SLICE_COUNT],
    w_z: &mut [f32; SLICE_COUNT],
    c_x: &mut [f32; SLICE_COUNT],
    c_y: &mut [f32; SLICE_COUNT],
    c_z: &mut [f32; SLICE_COUNT],
) {
    for i in 0..SLICE_COUNT {
        if populated[i] {
            continue;
        }
        let left = (0..i).rev().find(|&idx| populated[idx]);
        let right = ((i + 1)..SLICE_COUNT).find(|&idx| populated[idx]);
        let (a, b, t) = match (left, right) {
            (Some(l), Some(r)) => (l, r, (i - l) as f32 / (r - l) as f32),
            (Some(l), None) => (l, l, 0.0),
            (None, Some(r)) => (r, r, 0.0),
            (None, None) => continue,
        };
        let lerp = |arr: &[f32; SLICE_COUNT]| arr[a] + (arr[b] - arr[a]) * t;
        r_raw[i] = lerp(r_raw);
        w_x[i] = lerp(w_x);
        w_z[i] = lerp(w_z);
        c_x[i] = lerp(c_x);
        c_y[i] = lerp(c_y);
        c_z[i] = lerp(c_z);
    }
}

fn needs_primary_flip(class: WeaponClass, profile: &SliceProfile, rotation: Quat) -> bool {
    match class {
        WeaponClass::OneHandedHafted
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::Thrown => {
            let s_top: f32 = profile.r_smooth[45..64].iter().sum();
            let s_bot: f32 = profile.r_smooth[0..19].iter().sum();
            if s_bot > s_top * 1.12 {
                return true;
            }
            if s_top > s_bot * 1.12 {
                return false;
            }
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger => {
            let lower_peak =
                max_slice(&profile.w_z[5..27]).max(max_slice(&profile.r_smooth[5..27]));
            let upper_peak =
                max_slice(&profile.w_z[37..59]).max(max_slice(&profile.r_smooth[37..59]));
            if upper_peak > lower_peak * 1.12 {
                return true;
            }
            if lower_peak > upper_peak * 1.12 {
                return false;
            }
            let bot_end = mean_slice(&profile.r_smooth[0..6]);
            let top_end = mean_slice(&profile.r_smooth[58..64]);
            if bot_end < top_end * 0.78 {
                return true;
            }
            if top_end < bot_end * 0.78 {
                return false;
            }
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::Crossbow => {
            let front_prod = max_slice(&profile.w_x[35..62]);
            let back_prod = max_slice(&profile.w_x[2..29]);
            if back_prod > front_prod * 1.12 {
                return true;
            }
            if front_prod > back_prod * 1.12 {
                return false;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Staff | WeaponClass::Bow | WeaponClass::Wand => {
            rotation.rotate(Vec3::UP).y < 0.0
        }
        WeaponClass::Shield => false,
    }
}

fn needs_front_flip(
    class: WeaponClass,
    profile: &SliceProfile,
    points: &[Vec3],
    rotation: Quat,
) -> bool {
    match class {
        WeaponClass::OneHandedHafted
        | WeaponClass::TwoHandedHafted
        | WeaponClass::Polearm
        | WeaponClass::OneHandedBlade
        | WeaponClass::TwoHandedBlade
        | WeaponClass::Dagger
        | WeaponClass::Thrown => {
            let (s_min, s_max) = class.grip_search_band().unwrap_or((0.10, 0.30));
            let b0 = band_start(s_min);
            let b1 = band_end(s_max);
            let c_z_grip = mean_slice(&profile.c_z[b0..=b1]);
            let head_z = mean_slice(&profile.c_z[44..60]);
            let ecc = head_z - c_z_grip;
            let threshold = 0.01 * profile.extent();
            if ecc < -threshold {
                return true;
            }
            if ecc > threshold {
                return false;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Bow => {
            let riser_z = mean_slice(&profile.c_z[28..36]);
            let tips_z = 0.5 * (mean_slice(&profile.c_z[0..4]) + mean_slice(&profile.c_z[60..64]));
            let e_mid = riser_z - tips_z;
            if e_mid.abs() > 0.005 * profile.extent() {
                return e_mid < 0.0;
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Shield => {
            let (mut sum_x, mut sum_y) = (0.0_f32, 0.0_f32);
            let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
            for &pt in points {
                sum_x += pt.x;
                sum_y += pt.y;
                min_z = min_z.min(pt.z);
                max_z = max_z.max(pt.z);
            }
            let cx = sum_x / points.len() as f32;
            let cy = sum_y / points.len() as f32;
            let radius = 0.5 * profile.extent();
            let (mut center_z, mut center_n) = (0.0_f32, 0usize);
            let (mut rim_z, mut rim_n) = (0.0_f32, 0usize);
            for &pt in points {
                let d = ((pt.x - cx).powi(2) + (pt.y - cy).powi(2)).sqrt();
                if d < 0.35 * radius {
                    center_z += pt.z;
                    center_n += 1;
                } else if d > 0.70 * radius {
                    rim_z += pt.z;
                    rim_n += 1;
                }
            }
            let depth = max_z - min_z;
            if center_n > 0 && rim_n > 0 && depth > 1e-5 {
                let dome = (center_z / center_n as f32) - (rim_z / rim_n as f32);
                if dome < -0.02 * depth {
                    return true;
                }
                if dome > 0.02 * depth {
                    return false;
                }
            }
            rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0
        }
        WeaponClass::Staff | WeaponClass::Wand => rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).z < 0.0,
        WeaponClass::Crossbow => false,
    }
}

/// Where hands can close on a weapon of one class: its thickness profile, the band its main
/// hand is sought in and a hand's reach in slices.
struct Handle {
    class: WeaponClass,
    sections: Sections,
    band: (usize, usize),
    /// Slices a hand covers either side of its centre slice.
    half: usize,
    /// Least slices between the centre slices of two hands that do not overlap.
    apart: usize,
}

impl Handle {
    /// The handle of a weapon `length_m` long whose mesh `profile` slices; `None` for a class
    /// that is not held by a handle (`Shield`).
    fn new(class: WeaponClass, profile: &SliceProfile, length_m: f32) -> Option<Self> {
        let (s_min, s_max) = class.grip_search_band()?;
        let units_per_metre = profile.extent() / length_m;
        let sections = profile.sections(GUARD_GAP_M * units_per_metre);
        let hand_run = HAND_WIDTH_M.min(HAND_MOST_LENGTH_SHARE * length_m) * units_per_metre;
        let hand_slices = hand_run / sections.slice_length;
        Some(Self {
            class,
            sections,
            band: (band_start(s_min), band_end(s_max)),
            half: (0.5 * hand_slices).floor() as usize,
            apart: (hand_slices.ceil() as usize).max(1),
        })
    }

    /// The sections a hand has to close on. A blade's guard may wrap the hand (a knuckle bow,
    /// quillons curling down) and a stock carries a trigger guard, so those classes are held by
    /// the handle's core; a hafted weapon's hand stays clear of everything its head hangs
    /// around the haft.
    fn held(&self) -> &[Option<Section>; SLICE_COUNT] {
        match self.class {
            WeaponClass::OneHandedBlade
            | WeaponClass::TwoHandedBlade
            | WeaponClass::Dagger
            | WeaponClass::Crossbow => &self.sections.core,
            WeaponClass::OneHandedHafted
            | WeaponClass::TwoHandedHafted
            | WeaponClass::Polearm
            | WeaponClass::Bow
            | WeaponClass::Staff
            | WeaponClass::Wand
            | WeaponClass::Shield
            | WeaponClass::Thrown => &self.sections.whole,
        }
    }

    /// The slice the class's main hand goes to when the handle allows it: under the guard for
    /// blades and thrown weapons, else the class's usual share of the length.
    fn preferred(&self) -> usize {
        match self.class {
            WeaponClass::OneHandedBlade
            | WeaponClass::TwoHandedBlade
            | WeaponClass::Dagger
            | WeaponClass::Thrown => self.band.1,
            WeaponClass::OneHandedHafted => band_bin(0.22),
            WeaponClass::TwoHandedHafted | WeaponClass::Polearm => band_bin(0.54),
            WeaponClass::Bow | WeaponClass::Shield => band_bin(0.50),
            WeaponClass::Staff => band_bin(0.52),
            WeaponClass::Wand => band_bin(0.14),
            WeaponClass::Crossbow => band_bin(0.28),
        }
    }

    /// Thickness of the thickest slice under a hand centred on slice `centre`; `None` when the
    /// hand hangs off an end or over a slice that cuts nothing.
    fn thickness(&self, centre: usize) -> Option<f32> {
        let first = centre.checked_sub(self.half)?;
        let last = centre + self.half;
        if last >= SLICE_COUNT {
            return None;
        }
        let held = self.held();
        (first..=last).try_fold(0.0_f32, |most, bin| Some(most.max(held[bin]?.thickness())))
    }

    /// The handle's own `(widths, centre)` under a hand centred on slice `centre`: the middle
    /// value of the slices' cores, across `X` and across the other cross axis.
    fn core(&self, centre: usize) -> Option<([f32; 2], [f32; 2])> {
        let first = centre.saturating_sub(self.half);
        let last = (centre + self.half).min(SLICE_COUNT - 1);
        let cores: Vec<Section> = (first..=last)
            .filter_map(|bin| self.sections.core[bin])
            .collect();
        if cores.is_empty() {
            return None;
        }
        let middle = |value: fn(Section) -> f32| {
            let mut values: Vec<f32> = cores.iter().copied().map(value).collect();
            values.sort_by(f32::total_cmp);
            values[values.len() / 2]
        };
        Some((
            [
                middle(|section| section.widths()[0]),
                middle(|section| section.widths()[1]),
            ],
            [
                middle(|section| section.centre()[0]),
                middle(|section| section.centre()[1]),
            ],
        ))
    }

    fn handle_half_m(&self, centre: usize, units_per_metre: f32) -> Option<[f32; 2]> {
        let (widths, _) = self.core(centre)?;
        Some(widths.map(|width| 0.5 * width / units_per_metre))
    }

    fn is_round(&self, centre: usize) -> bool {
        self.core(centre).is_some_and(|([across_x, across_c], _)| {
            across_x.max(across_c) <= HANDLE_ROUND_RATIO * across_x.min(across_c)
        })
    }

    /// The thinnest hand-wide stretch whose centre lies in the class's band.
    fn thinnest(&self) -> Option<f32> {
        (self.band.0..=self.band.1)
            .filter_map(|centre| self.thickness(centre))
            .min_by(f32::total_cmp)
    }

    /// The thickest a handle-like slice of this weapon is.
    fn limit(&self) -> Option<f32> {
        Some(HANDLE_SLACK * self.thinnest()?)
    }

    /// Whether a hand centred on slice `centre` closes on a handle-like stretch.
    fn is_on_handle(&self, centre: usize) -> bool {
        match (self.thickness(centre), self.limit()) {
            (Some(thickness), Some(limit)) => thickness <= limit,
            _ => false,
        }
    }

    /// The best of `centres` for a hand wanted on slice `wanted`: among the handle-like ones,
    /// the roughly round ones when there are any, the one that is nearest, a thicker stretch
    /// counting as further by `thickness_weight` (see [`GRIP_THICKNESS_WEIGHT`]).
    fn choose(
        &self,
        centres: impl Iterator<Item = usize>,
        wanted: usize,
        thickness_weight: f32,
    ) -> Option<usize> {
        let thinnest = self.thinnest()?;
        let on_handle: Vec<(usize, f32)> = centres
            .filter_map(|centre| Some((centre, self.thickness(centre)?)))
            .filter(|(_, thickness)| *thickness <= HANDLE_SLACK * thinnest)
            .collect();
        let round: Vec<(usize, f32)> = on_handle
            .iter()
            .copied()
            .filter(|(centre, _)| self.is_round(*centre))
            .collect();
        let choices = if round.is_empty() { on_handle } else { round };
        let cost = |(centre, thickness): (usize, f32)| {
            centre.abs_diff(wanted) as f32 / SLICE_COUNT as f32
                + thickness_weight * (thickness / thinnest - 1.0).max(0.0)
        };
        choices
            .into_iter()
            .min_by(|lhs, rhs| cost(*lhs).total_cmp(&cost(*rhs)))
            .map(|(centre, _)| centre)
    }

    /// The main hand's centre slice: the best handle-like stretch of the band for where the
    /// class holds a weapon, or that place itself when the band has none.
    fn primary(&self) -> usize {
        let preferred = self.preferred();
        self.choose(self.band.0..=self.band.1, preferred, GRIP_THICKNESS_WEIGHT)
            .unwrap_or(preferred)
    }

    /// The off hand's centre slice for a main hand on slice `primary`: on the side `wanted`
    /// (slices from the main hand, signed) points to and clear of the main hand, the
    /// handle-like stretch nearest it (the arms' reach sets the spacing, so thickness does not
    /// move it); the thinnest stretch there when none is handle-like.
    fn secondary(&self, primary: usize, wanted: f32) -> Option<usize> {
        let centres = if wanted < 0.0 {
            0..=primary.checked_sub(self.apart)?
        } else {
            primary + self.apart..=SLICE_COUNT - 1
        };
        let wanted_bin = (primary as f32 + wanted)
            .round()
            .clamp(0.0, (SLICE_COUNT - 1) as f32) as usize;
        self.choose(centres.clone(), wanted_bin, 0.0).or_else(|| {
            centres
                .filter_map(|centre| Some((centre, self.thickness(centre)?)))
                .min_by(|lhs, rhs| lhs.1.total_cmp(&rhs.1))
                .map(|(centre, _)| centre)
        })
    }

    /// How far the handle stays handle-like from the centre of slice `primary`, in profile
    /// units: `[toward the butt, toward the tip]`.
    fn run(&self, primary: usize) -> Option<[f32; 2]> {
        let limit = self.limit()?;
        let held = self.held();
        let is_handle =
            |bin: &usize| held[*bin].is_some_and(|section| section.thickness() <= limit);
        let below = (0..primary).rev().take_while(is_handle).count();
        let above = (primary + 1..SLICE_COUNT).take_while(is_handle).count();
        let length = self.sections.slice_length;
        Some([(below as f32 + 0.5) * length, (above as f32 + 0.5) * length])
    }
}

/// The primary grip of a weapon `length_m` long, in the space of `points` (the canonical axes,
/// any scale): the centre of the handle where the class's main hand closes on it.
fn find_grip_origin(
    class: WeaponClass,
    profile: &SliceProfile,
    points: &[Vec3],
    length_m: f32,
) -> Vec3 {
    let Some(handle) = Handle::new(class, profile, length_m) else {
        // A shield rides its inner back face: the centre of the face against the forearm.
        let mut sum_x = 0.0_f32;
        let mut sum_y = 0.0_f32;
        let mut min_z = f32::INFINITY;
        for &pt in points {
            sum_x += pt.x;
            sum_y += pt.y;
            min_z = min_z.min(pt.z);
        }
        let inv = 1.0 / points.len() as f32;
        return Vec3::new(sum_x * inv, sum_y * inv, min_z);
    };

    let bin = handle.primary();
    let along = profile.slice_primary(bin);
    if class == WeaponClass::Crossbow {
        let [x, y] = handle
            .core(bin)
            .map_or([profile.c_x[bin], profile.c_y[bin]], |(_, centre)| centre);
        Vec3::new(x, y, along)
    } else {
        let [x, z] = handle
            .core(bin)
            .map_or([profile.c_x[bin], profile.c_z[bin]], |(_, centre)| centre);
        Vec3::new(x, along, z)
    }
}

fn build_weapon_meta(
    class: WeaponClass,
    length_m: f32,
    baked: &[Vec3],
    profile: &SliceProfile,
) -> WeaponMeta {
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
    for &pt in baked {
        min_y = min_y.min(pt.y);
        max_y = max_y.max(pt.y);
        min_z = min_z.min(pt.z);
        max_z = max_z.max(pt.z);
    }

    let wanted_secondary_m = match class {
        WeaponClass::TwoHandedBlade => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.18);
            let low = (min_y + 0.03).min(-0.04);
            Some(raw.clamp(low, -0.04))
        }
        WeaponClass::TwoHandedHafted => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.36);
            let low = (min_y + 0.06).min(-0.12);
            Some(raw.clamp(low, -0.12))
        }
        WeaponClass::Polearm => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.55);
            let low = (min_y + 0.06).min(-0.18);
            Some(raw.clamp(low, -0.18))
        }
        WeaponClass::Staff => {
            let raw = class.default_secondary_grip_m().unwrap_or(-0.42);
            let low = (min_y + 0.06).min(-0.15);
            Some(raw.clamp(low, -0.15))
        }
        WeaponClass::Crossbow => {
            let raw = class.default_secondary_grip_m().unwrap_or(0.22);
            let high = (max_z - 0.05).max(0.06);
            Some(raw.clamp(0.06, high))
        }
        _ => None,
    };
    // The mesh is in metres here, so slices and metres convert by the slice length alone.
    let handle = Handle::new(class, profile, profile.extent());
    let slice_length_m = profile.slice_length();
    let grip_bin = profile.bin_at(0.0);
    let secondary_bin = wanted_secondary_m.and_then(|wanted_m| {
        handle
            .as_ref()?
            .secondary(grip_bin, wanted_m / slice_length_m)
    });
    let secondary_grip_m = match secondary_bin {
        Some(bin) => Some((bin as f32 - grip_bin as f32) * slice_length_m),
        None => wanted_secondary_m,
    };
    let handle_half_m = |bin: usize| handle.as_ref()?.handle_half_m(bin, 1.0);

    let tip_offset_m = match class {
        WeaponClass::Bow => [0.0, 0.04_f32.min(max_y * 0.25), 0.06],
        WeaponClass::Crossbow => [0.0, profile.c_y[SLICE_COUNT - 1], max_z],
        WeaponClass::Shield => [0.0, 0.0, max_z],
        WeaponClass::OneHandedHafted | WeaponClass::TwoHandedHafted => {
            let head_z = baked
                .iter()
                .filter(|pt| pt.y >= max_y * 0.65)
                .map(|pt| pt.z)
                .fold(0.0_f32, f32::max);
            [profile.c_x[56], max_y * 0.88, head_z]
        }
        _ => [
            profile.c_x[SLICE_COUNT - 1],
            max_y,
            profile.c_z[SLICE_COUNT - 1],
        ],
    };

    let blade_base_m = match class {
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger => {
            let guard_bin = (5..27)
                .max_by(|&a, &b| profile.w_z[a].total_cmp(&profile.w_z[b]))
                .unwrap_or(14);
            let base_y = profile
                .slice_primary((guard_bin + 2).min(SLICE_COUNT - 1))
                .max(0.05 * max_y);
            Some([0.0, base_y, 0.0])
        }
        WeaponClass::OneHandedHafted | WeaponClass::TwoHandedHafted | WeaponClass::Polearm => {
            let shaft_r = mean_slice(&profile.r_smooth[20..40]).max(1e-4);
            let head_start = (40..SLICE_COUNT)
                .find(|&idx| profile.r_smooth[idx] > shaft_r * 1.30)
                .unwrap_or(48);
            Some([
                0.0,
                profile.slice_primary(head_start).max(0.55 * max_y),
                0.0,
            ])
        }
        WeaponClass::Thrown => Some([0.0, 0.70 * max_y, 0.0]),
        WeaponClass::Bow
        | WeaponClass::Crossbow
        | WeaponClass::Staff
        | WeaponClass::Wand
        | WeaponClass::Shield => None,
    };

    let (bowstring_top_m, bowstring_bottom_m, bowstring_nock_m) = if class == WeaponClass::Bow {
        let top_band = min_y + 0.94 * (max_y - min_y);
        let bot_band = min_y + 0.06 * (max_y - min_y);
        let top = baked
            .iter()
            .copied()
            .filter(|pt| pt.y >= top_band)
            .min_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap_or(Vec3::new(0.0, max_y, min_z));
        let bot = baked
            .iter()
            .copied()
            .filter(|pt| pt.y <= bot_band)
            .min_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap_or(Vec3::new(0.0, min_y, min_z));
        let nock = (top + bot) * 0.5;
        (
            Some(top.to_array()),
            Some(bot.to_array()),
            Some(nock.to_array()),
        )
    } else {
        (None, None, None)
    };

    WeaponMeta {
        id: String::new(),
        class,
        length_m,
        primary_grip_m: [0.0, 0.0, 0.0],
        secondary_grip_m,
        primary_handle_half_m: handle_half_m(grip_bin),
        secondary_handle_half_m: secondary_bin.and_then(handle_half_m),
        handle_run_m: handle.as_ref().and_then(|handle| handle.run(grip_bin)),
        tip_offset_m,
        blade_base_m,
        bowstring_top_m,
        bowstring_bottom_m,
        bowstring_nock_m,
        grip_cant_deg: class.grip_cant_deg(),
        clamp_offhand_ik: class.clamp_offhand_ik(),
        default_active_socket: class.default_active_socket(),
        default_stow_socket: class.default_stow_socket(),
    }
}

/// Packs a single flattened [`RigidMesh`] into a self-contained, 4-byte-aligned glTF 2.0 GLB with
/// identity node transform, float32 vertex attributes, updated `POSITION` `min`/`max` bounds, and
/// any embedded PBR textures.
pub fn pack_rigid_mesh_glb(mesh: &RigidMesh) -> Result<Vec<u8>, RigError> {
    let mut binary = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();

    let (min_pos, max_pos) = position_bounds(&mesh.positions);
    let pos_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.positions);
    let pos_acc = accessors.len();
    accessors.push(json!({
        "bufferView": pos_view,
        "componentType": FLOAT,
        "count": mesh.positions.len(),
        "type": "VEC3",
        "min": min_pos,
        "max": max_pos,
    }));

    let nrm_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.normals);
    let nrm_acc = accessors.len();
    accessors.push(json!({
        "bufferView": nrm_view,
        "componentType": FLOAT,
        "count": mesh.normals.len(),
        "type": "VEC3",
    }));

    let uv_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.uvs);
    let uv_acc = accessors.len();
    accessors.push(json!({
        "bufferView": uv_view,
        "componentType": FLOAT,
        "count": mesh.uvs.len(),
        "type": "VEC2",
    }));

    let mut attributes = Map::new();
    attributes.insert("POSITION".to_owned(), json!(pos_acc));
    attributes.insert("NORMAL".to_owned(), json!(nrm_acc));
    attributes.insert("TEXCOORD_0".to_owned(), json!(uv_acc));

    let has_tangents = mesh
        .tangents
        .iter()
        .any(|t| t[0] * t[0] + t[1] * t[1] + t[2] * t[2] > 1e-8);
    if has_tangents {
        let tan_view = push_f32_view(&mut binary, &mut buffer_views, &mesh.tangents);
        let tan_acc = accessors.len();
        accessors.push(json!({
            "bufferView": tan_view,
            "componentType": FLOAT,
            "count": mesh.tangents.len(),
            "type": "VEC4",
        }));
        attributes.insert("TANGENT".to_owned(), json!(tan_acc));
    }

    let idx_view = push_u32_view(&mut binary, &mut buffer_views, &mesh.indices);
    let idx_acc = accessors.len();
    accessors.push(json!({
        "bufferView": idx_view,
        "componentType": UNSIGNED_INT,
        "count": mesh.indices.len(),
        "type": "SCALAR",
    }));

    let mut images = Vec::new();
    let mut textures = Vec::new();
    let mut add_texture = |picture: &Option<Picture>| -> Option<usize> {
        let picture = picture.as_ref()?;
        let view = push_raw_view(&mut binary, &mut buffer_views, &picture.bytes);
        let mime = match picture.kind {
            PictureKind::Png => "image/png",
            PictureKind::Jpeg => "image/jpeg",
            PictureKind::Webp => "image/webp",
        };
        let image_index = images.len();
        images.push(json!({
            "bufferView": view,
            "mimeType": mime,
        }));
        let tex_index = textures.len();
        textures.push(json!({ "source": image_index }));
        Some(tex_index)
    };

    let mut pbr = Map::new();
    pbr.insert("baseColorFactor".to_owned(), json!(mesh.base_colour_factor));
    pbr.insert("metallicFactor".to_owned(), json!(mesh.metallic_factor));
    pbr.insert("roughnessFactor".to_owned(), json!(mesh.roughness_factor));
    if let Some(tex) = add_texture(&mesh.base_colour) {
        pbr.insert("baseColorTexture".to_owned(), json!({ "index": tex }));
    }
    if let Some(tex) = add_texture(&mesh.metallic_roughness) {
        pbr.insert(
            "metallicRoughnessTexture".to_owned(),
            json!({ "index": tex }),
        );
    }
    let mut material = Map::new();
    material.insert("pbrMetallicRoughness".to_owned(), Value::Object(pbr));
    if let Some(tex) = add_texture(&mesh.normal_map) {
        material.insert(
            "normalTexture".to_owned(),
            json!({ "index": tex, "scale": mesh.normal_scale }),
        );
    }
    if let Some(tex) = add_texture(&mesh.occlusion_map) {
        material.insert(
            "occlusionTexture".to_owned(),
            json!({ "index": tex, "strength": mesh.occlusion_strength }),
        );
    }
    if mesh.emissive_factor.iter().any(|&v| v > 0.0) {
        material.insert("emissiveFactor".to_owned(), json!(mesh.emissive_factor));
    }

    let mut root = Map::new();
    root.insert(
        "asset".to_owned(),
        json!({ "version": "2.0", "generator": "df-rig" }),
    );
    root.insert("scene".to_owned(), json!(0));
    root.insert("scenes".to_owned(), json!([{ "nodes": [0] }]));
    root.insert("nodes".to_owned(), json!([{ "name": "Weapon", "mesh": 0 }]));
    root.insert(
        "meshes".to_owned(),
        json!([{
            "primitives": [{
                "attributes": Value::Object(attributes),
                "indices": idx_acc,
                "material": 0,
                "mode": 4
            }]
        }]),
    );
    root.insert(
        "materials".to_owned(),
        Value::Array(vec![Value::Object(material)]),
    );
    if !textures.is_empty() {
        root.insert("textures".to_owned(), Value::Array(textures));
        root.insert("images".to_owned(), Value::Array(images));
    }
    root.insert("accessors".to_owned(), Value::Array(accessors));
    root.insert("bufferViews".to_owned(), Value::Array(buffer_views));
    root.insert(
        "buffers".to_owned(),
        json!([{ "byteLength": binary.len() }]),
    );

    if binary.len() > u32::MAX as usize {
        return Err(RigError::InvalidGlb {
            cause: GlbCause::OutOfRange,
        });
    }
    glb::pack_glb_chunks(&Value::Object(root), Some(&binary), &[])
}

fn push_f32_view<const N: usize>(
    binary: &mut Vec<u8>,
    views: &mut Vec<Value>,
    rows: &[[f32; N]],
) -> usize {
    align4(binary);
    let offset = binary.len();
    for row in rows {
        for value in row {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn push_u32_view(binary: &mut Vec<u8>, views: &mut Vec<Value>, values: &[u32]) -> usize {
    align4(binary);
    let offset = binary.len();
    for value in values {
        binary.extend_from_slice(&value.to_le_bytes());
    }
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn push_raw_view(binary: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8]) -> usize {
    align4(binary);
    let offset = binary.len();
    binary.extend_from_slice(bytes);
    let length = binary.len() - offset;
    let index = views.len();
    views.push(json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": length,
    }));
    index
}

fn align4(bytes: &mut Vec<u8>) {
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
}

fn position_bounds(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut min_xyz = [f32::INFINITY; 3];
    let mut max_xyz = [f32::NEG_INFINITY; 3];
    for pos in positions {
        for axis in 0..3 {
            min_xyz[axis] = min_xyz[axis].min(pos[axis]);
            max_xyz[axis] = max_xyz[axis].max(pos[axis]);
        }
    }
    (min_xyz, max_xyz)
}

fn to_f64(value: [f32; 3]) -> [f64; 3] {
    [
        f64::from(value[0]),
        f64::from(value[1]),
        f64::from(value[2]),
    ]
}

fn sub_f64(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn triangle_area_f64(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3]) -> f64 {
    let e1 = sub_f64(p1, p0);
    let e2 = sub_f64(p2, p0);
    let cx = e1[1] * e2[2] - e1[2] * e2[1];
    let cy = e1[2] * e2[0] - e1[0] * e2[2];
    let cz = e1[0] * e2[1] - e1[1] * e2[0];
    0.5 * (cx * cx + cy * cy + cz * cz).sqrt()
}

fn band_bin(s: f32) -> usize {
    ((s * SLICE_COUNT as f32).floor() as usize).min(SLICE_COUNT - 1)
}

fn band_start(s_min: f32) -> usize {
    band_bin(s_min)
}

fn band_end(s_max: f32) -> usize {
    band_bin(s_max)
}

fn max_slice(values: &[f32]) -> f32 {
    values.iter().copied().fold(0.0_f32, f32::max)
}

fn mean_slice(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f32>() / values.len() as f32
}
