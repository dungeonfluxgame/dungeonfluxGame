//! Pure-Rust auto-grip weapon normalization (`planning/battle-weapon-rigging-architecture.md`,
//! Sections 2 & 3). Aligns arbitrary static weapon, shield, or focus GLBs to a single canonical
//! coordinate contract (grip at `(0, 0, 0)`, `+Y` shaft/blade, `+Z` cutting edge/front, real-world
//! SRD metres) using triangle-area-weighted 3x3 cyclic Jacobi PCA, deterministic 64-slice sign
//! disambiguation, archetype-banded handle-pinch waist detection, and 4-byte-aligned GLB baking.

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

    /// Normalized `[s_min, s_max]` search band along primary length for handle-pinch detection,
    /// or `None` for flat shields anchored at their inner back face.
    #[must_use]
    pub const fn grip_search_band(self) -> Option<(f32, f32)> {
        match self {
            Self::OneHandedBlade | Self::Dagger | Self::Thrown => Some((0.06, 0.26)),
            Self::TwoHandedBlade => Some((0.12, 0.28)),
            Self::OneHandedHafted => Some((0.10, 0.36)),
            Self::TwoHandedHafted | Self::Polearm => Some((0.42, 0.66)),
            Self::Bow => Some((0.44, 0.56)),
            Self::Staff => Some((0.44, 0.58)),
            Self::Wand => Some((0.06, 0.24)),
            Self::Crossbow => Some((0.18, 0.40)),
            Self::Shield => None,
        }
    }

    /// Default signed secondary off-hand grip offset along `+Y` (or `+Z` for `Crossbow`), in
    /// metres.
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

    /// Whether short-hilt analytic 2-bone off-hand IK should clamp off-hand drift.
    #[must_use]
    pub const fn clamp_offhand_ik(self) -> bool {
        matches!(self, Self::TwoHandedBlade | Self::Crossbow)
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
    /// Signed offset along weapon `+Y` (or `+Z` for `Crossbow`) where the off-hand grips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_grip_m: Option<f32>,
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
    /// Whether short-hilt analytic 2-bone off-hand IK should clamp left-hand drift.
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
    let grip_provisional = find_grip_origin(class, &profile, &provisional);
    let scale = target_length_m / raw_length;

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
}

impl SliceProfile {
    fn slice_primary(&self, bin: usize) -> f32 {
        let t = (bin as f32 + 0.5) / SLICE_COUNT as f32;
        self.primary_min + t * (self.primary_max - self.primary_min)
    }

    fn extent(&self) -> f32 {
        self.primary_max - self.primary_min
    }
}

fn primary_coord(point: Vec3, class: WeaponClass) -> f32 {
    if class == WeaponClass::Crossbow {
        point.z
    } else {
        point.y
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
    // Sample edges of triangles that span multiple slices so sparse synthetic meshes fill bins.
    for tri in indices.as_chunks::<3>().0 {
        let verts = [
            points[tri[0] as usize],
            points[tri[1] as usize],
            points[tri[2] as usize],
        ];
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

fn find_grip_origin(class: WeaponClass, profile: &SliceProfile, points: &[Vec3]) -> Vec3 {
    if class == WeaponClass::Shield {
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
    }

    let (s_min, s_max) = class.grip_search_band().unwrap_or((0.10, 0.30));
    let b0 = band_start(s_min);
    let b1 = band_end(s_max);

    let bin = match class {
        WeaponClass::OneHandedBlade | WeaponClass::Dagger | WeaponClass::Thrown => {
            let min_bin = argmin_in_band(&profile.r_smooth, b0, b1);
            let min_r = profile.r_smooth[min_bin];
            let biased_two = (min_bin + 2).min(b1);
            let biased_one = (min_bin + 1).min(b1);
            if profile.r_smooth[biased_two] <= min_r * 1.45 {
                biased_two
            } else if profile.r_smooth[biased_one] <= min_r * 1.45 {
                biased_one
            } else {
                min_bin
            }
        }
        WeaponClass::TwoHandedBlade => {
            let valley_start = band_start(0.06);
            let min_bin = argmin_in_band(&profile.r_smooth, valley_start, b1);
            let min_r = profile.r_smooth[min_bin];
            let valley_bins: Vec<usize> = (valley_start..=b1)
                .filter(|&idx| profile.r_smooth[idx] <= min_r * 1.15)
                .collect();
            if valley_bins.is_empty() {
                min_bin
            } else {
                // Upper quarter of the hilt valley (dominant hand sits just below crossguard).
                let pick = (valley_bins.len() * 3) / 4;
                valley_bins[pick.min(valley_bins.len() - 1)]
            }
        }
        WeaponClass::OneHandedHafted => {
            let (min_bin, is_flat) = band_waist_or_flat(&profile.r_smooth, b0, b1);
            if is_flat { band_bin(0.22) } else { min_bin }
        }
        WeaponClass::TwoHandedHafted | WeaponClass::Polearm => {
            let (min_bin, is_flat) = band_waist_or_flat(&profile.r_smooth, b0, b1);
            if is_flat { band_bin(0.54) } else { min_bin }
        }
        WeaponClass::Bow => argmin_tie_broken(&profile.r_smooth, b0, b1, band_bin(0.50)),
        WeaponClass::Staff => {
            let (min_bin, is_flat) = band_waist_or_flat(&profile.r_smooth, b0, b1);
            if is_flat { band_bin(0.52) } else { min_bin }
        }
        WeaponClass::Wand => argmin_tie_broken(&profile.r_smooth, b0, b1, band_bin(0.14)),
        WeaponClass::Crossbow => argmin_tie_broken(&profile.r_smooth, b0, b1, band_bin(0.28)),
        WeaponClass::Shield => unreachable!(),
    };

    if class == WeaponClass::Crossbow {
        Vec3::new(
            profile.c_x[bin],
            profile.c_y[bin],
            profile.slice_primary(bin),
        )
    } else {
        Vec3::new(
            profile.c_x[bin],
            profile.slice_primary(bin),
            profile.c_z[bin],
        )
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

    let secondary_grip_m = match class {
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
            let raw = -(0.28 * length_m).min(0.65);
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
pub(crate) fn pack_rigid_mesh_glb(mesh: &RigidMesh) -> Result<Vec<u8>, RigError> {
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
        material.insert("normalTexture".to_owned(), json!({ "index": tex }));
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

fn argmin_in_band(values: &[f32; SLICE_COUNT], b0: usize, b1: usize) -> usize {
    (b0..=b1)
        .min_by(|&a, &b| values[a].total_cmp(&values[b]))
        .unwrap_or(b0)
}

fn band_waist_or_flat(values: &[f32; SLICE_COUNT], b0: usize, b1: usize) -> (usize, bool) {
    let min_bin = argmin_in_band(values, b0, b1);
    let min_r = values[min_bin];
    let max_r = max_slice(&values[b0..=b1]);
    let is_flat = (max_r - min_r) <= 0.05 * min_r.max(1e-4);
    (min_bin, is_flat)
}

fn argmin_tie_broken(values: &[f32; SLICE_COUNT], b0: usize, b1: usize, prefer: usize) -> usize {
    let min_bin = argmin_in_band(values, b0, b1);
    let threshold = values[min_bin] * 1.05 + 1e-5;
    (b0..=b1)
        .filter(|&idx| values[idx] <= threshold)
        .min_by_key(|&idx| idx.abs_diff(prefer))
        .unwrap_or(min_bin)
}
