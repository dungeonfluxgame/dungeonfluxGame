use super::types::WeaponClass;
use crate::error::{RigError, WeaponCause};
use crate::math::{Quat, Vec3};

/// Number of cyclic Jacobi sweeps for 3x3 symmetric eigen-decomposition.
const JACOBI_SWEEPS: usize = 10;

pub(super) struct PcaResult {
    pub(super) eigenvalues: [f64; 3],
    pub(super) eigenvectors: [Vec3; 3],
}

pub(super) fn area_weighted_pca(
    positions: &[[f32; 3]],
    indices: &[u32],
) -> Result<PcaResult, RigError> {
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

pub(super) fn assign_provisional_axes(class: WeaponClass, pca: &PcaResult) -> (Vec3, Vec3, Vec3) {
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

pub(super) fn rotate_positions(positions: &[[f32; 3]], rotation: Quat) -> Vec<Vec3> {
    positions
        .iter()
        .map(|pos| rotation.rotate(Vec3::from_array(*pos)))
        .collect()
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
