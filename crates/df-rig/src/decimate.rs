//! UV-seam-preserving Garland-Heckbert Quadric Error Metric (QEM) decimation for static PBR
//! [`RigidMesh`] assets.
//!
//! Collapses spatial position groups in lockstep so duplicate vertices along UV chart seams never
//! split open into cracks, never merge across distinct UV charts, and preserve all embedded glTF
//! PBR texture maps and factors.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::error::RigError;
use crate::rig::RigidMesh;
use crate::weapon::pack_rigid_mesh_glb;

/// Quantization grid for welding duplicate UV-seam vertices sharing a 3D spatial position (1e-5 m).
const WELD_SCALE: f64 = 100_000.0;
/// Penalty weight applied to boundary and UV-seam wall planes to keep chart borders crisp.
const SEAM_WALL_WEIGHT: f64 = 12.0;
/// Penalty weight applied to sharp geometric crease/ridge edges (blade edges, bevels, tips).
const CREASE_WALL_WEIGHT: f64 = 6.0;
/// Cosine threshold (~40 deg) for detecting sharp dihedral ridges to preserve.
const CREASE_COS_THRESHOLD: f64 = 0.766;
/// Minimum dot product between pre- and post-collapse triangle normals to reject inversions.
const MIN_NORMAL_DOT: f64 = 0.05;

/// Symmetric 4x4 quadric matrix stored as 10 upper-triangular elements:
/// `[q00, q01, q02, q03, q11, q12, q13, q22, q23, q33]`.
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn from_plane(a: f64, b: f64, c: f64, d: f64, weight: f64) -> Self {
        Self([
            a * a * weight,
            a * b * weight,
            a * c * weight,
            a * d * weight,
            b * b * weight,
            b * c * weight,
            b * d * weight,
            c * c * weight,
            c * d * weight,
            d * d * weight,
        ])
    }

    fn add_assign(&mut self, other: Self) {
        for (dst, src) in self.0.iter_mut().zip(other.0.iter()) {
            *dst += *src;
        }
    }

    fn add(mut self, other: Self) -> Self {
        self.add_assign(other);
        self
    }

    fn evaluate(self, p: [f64; 3]) -> f64 {
        let [x, y, z] = p;
        let q = self.0;
        let val = q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9];
        val.max(0.0)
    }

    /// Solves the 3x3 linear system for the optimal minimizer if well-conditioned.
    fn solve_optimal(self) -> Option<[f64; 3]> {
        let q = self.0;
        let a00 = q[0];
        let a01 = q[1];
        let a02 = q[2];
        let a11 = q[4];
        let a12 = q[5];
        let a22 = q[7];
        let b0 = -q[3];
        let b1 = -q[6];
        let b2 = -q[8];

        let c00 = a11 * a22 - a12 * a12;
        let c01 = -(a01 * a22 - a12 * a02);
        let c02 = a01 * a12 - a11 * a02;
        let det = a00 * c00 + a01 * c01 + a02 * c02;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let c11 = a00 * a22 - a02 * a02;
        let c12 = -(a00 * a12 - a01 * a02);
        let c22 = a00 * a11 - a01 * a01;
        let inv = 1.0 / det;
        let x = (c00 * b0 + c01 * b1 + c02 * b2) * inv;
        let y = (c01 * b0 + c11 * b1 + c12 * b2) * inv;
        let z = (c02 * b0 + c12 * b1 + c22 * b2) * inv;
        if x.is_finite() && y.is_finite() && z.is_finite() {
            Some([x, y, z])
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
struct CollapseCandidate {
    cost: f64,
    ga: usize,
    gb: usize,
    ver_a: u32,
    ver_b: u32,
    /// `0` => keep `ga`, `1` => keep `gb`, `2` => interior optimal point `target_pos`
    mode: u8,
    target_pos: [f64; 3],
    target_t: f64,
}

impl PartialEq for CollapseCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.cost == other.cost && self.ga == other.ga && self.gb == other.gb
    }
}
impl Eq for CollapseCandidate {}
impl PartialOrd for CollapseCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for CollapseCandidate {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap by cost, deterministic tie-break on group ids.
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| other.ga.cmp(&self.ga))
            .then_with(|| other.gb.cmp(&self.gb))
    }
}

#[derive(Clone, Copy)]
struct Tri {
    v: [usize; 3],
    alive: bool,
}

/// Decimates a [`RigidMesh`] to approximately `target_triangles` while preserving UV chart seams,
/// smooth shading normals, tangent frames, and all embedded PBR textures.
#[must_use]
pub fn decimate_rigid_mesh(mesh: &RigidMesh, target_triangles: usize) -> RigidMesh {
    let initial_tris = mesh.indices.len() / 3;
    if initial_tris <= target_triangles || target_triangles < 4 || mesh.positions.is_empty() {
        return mesh.clone();
    }

    let n_verts = mesh.positions.len();
    let mut positions: Vec<[f64; 3]> = mesh
        .positions
        .iter()
        .map(|p| [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])])
        .collect();
    let mut normals: Vec<[f64; 3]> = if mesh.normals.len() == n_verts {
        mesh.normals
            .iter()
            .map(|n| [f64::from(n[0]), f64::from(n[1]), f64::from(n[2])])
            .collect()
    } else {
        vec![[0.0, 1.0, 0.0]; n_verts]
    };
    let mut uvs: Vec<[f64; 2]> = if mesh.uvs.len() == n_verts {
        mesh.uvs
            .iter()
            .map(|u| [f64::from(u[0]), f64::from(u[1])])
            .collect()
    } else {
        vec![[0.0, 0.0]; n_verts]
    };

    // 1. Weld spatially coincident vertices into position groups (UV-seam twins share one group).
    let mut pos_map: HashMap<(i64, i64, i64), usize> = HashMap::with_capacity(n_verts);
    let mut vert_group = vec![0_usize; n_verts];
    let mut group_verts: Vec<Vec<usize>> = Vec::new();
    let mut group_pos: Vec<[f64; 3]> = Vec::new();
    for (vi, &p) in positions.iter().enumerate() {
        let key = (
            (p[0] * WELD_SCALE).round() as i64,
            (p[1] * WELD_SCALE).round() as i64,
            (p[2] * WELD_SCALE).round() as i64,
        );
        let g = *pos_map.entry(key).or_insert_with(|| {
            let id = group_verts.len();
            group_verts.push(Vec::new());
            group_pos.push(p);
            id
        });
        vert_group[vi] = g;
        group_verts[g].push(vi);
    }
    let n_groups = group_verts.len();

    // 2. Build triangle list and group->triangle adjacency.
    let mut tris: Vec<Tri> = Vec::with_capacity(initial_tris);
    let mut group_tris: Vec<Vec<usize>> = vec![Vec::new(); n_groups];
    for chunk in mesh.indices.as_chunks::<3>().0 {
        let v = [chunk[0] as usize, chunk[1] as usize, chunk[2] as usize];
        if v[0] >= n_verts || v[1] >= n_verts || v[2] >= n_verts {
            continue;
        }
        let g0 = vert_group[v[0]];
        let g1 = vert_group[v[1]];
        let g2 = vert_group[v[2]];
        if g0 == g1 || g1 == g2 || g2 == g0 {
            continue;
        }
        let ti = tris.len();
        tris.push(Tri { v, alive: true });
        group_tris[g0].push(ti);
        group_tris[g1].push(ti);
        group_tris[g2].push(ti);
    }

    let mut alive_tris = tris.len();
    if alive_tris <= target_triangles {
        return mesh.clone();
    }

    // 3. Accumulate triangle-plane quadrics + UV-seam / open-boundary wall planes.
    let mut quadrics = vec![Quadric::default(); n_groups];
    // Spatial edges can have distinct vertex pairs on opposite sides of a UV seam.
    type EdgeFace = (usize, usize, usize);
    let mut edge_faces: HashMap<(usize, usize), Vec<EdgeFace>> =
        HashMap::with_capacity(alive_tris * 2);

    for (ti, tri) in tris.iter().enumerate() {
        let g = [
            vert_group[tri.v[0]],
            vert_group[tri.v[1]],
            vert_group[tri.v[2]],
        ];
        let p0 = group_pos[g[0]];
        let p1 = group_pos[g[1]];
        let p2 = group_pos[g[2]];
        if let Some((n, _area)) = tri_normal_area(p0, p1, p2) {
            // Unit-weight fundamental error quadrics preserve small high-detail features
            // (sharp blade tips, guard spikes, bevel ridges) instead of letting tiny-area tips
            // collapse ahead of broad flat surfaces.
            let d = -dot3(n, p0);
            let q = Quadric::from_plane(n[0], n[1], n[2], d, 1.0);
            quadrics[g[0]].add_assign(q);
            quadrics[g[1]].add_assign(q);
            quadrics[g[2]].add_assign(q);
        }
        for e in 0..3 {
            let va = tri.v[e];
            let vb = tri.v[(e + 1) % 3];
            let ga = vert_group[va];
            let gb = vert_group[vb];
            let (ek, vlo, vhi) = if ga < gb {
                ((ga, gb), va, vb)
            } else {
                ((gb, ga), vb, va)
            };
            edge_faces.entry(ek).or_default().push((ti, vlo, vhi));
        }
    }

    let mut group_is_seam: Vec<bool> = group_verts.iter().map(|vs| vs.len() > 1).collect();
    let mut group_is_boundary = vec![false; n_groups];

    for (&(ga, gb), faces) in &edge_faces {
        let is_open = faces.len() == 1;
        let is_uv_seam = faces.len() >= 2
            && faces
                .windows(2)
                .any(|w| w[0].1 != w[1].1 || w[0].2 != w[1].2);
        if is_open {
            group_is_boundary[ga] = true;
            group_is_boundary[gb] = true;
        }
        if is_uv_seam {
            group_is_seam[ga] = true;
            group_is_seam[gb] = true;
        }
        let is_crease = if faces.len() == 2 {
            let t0 = tris[faces[0].0];
            let t1 = tris[faces[1].0];
            match (
                tri_normal_area(
                    group_pos[vert_group[t0.v[0]]],
                    group_pos[vert_group[t0.v[1]]],
                    group_pos[vert_group[t0.v[2]]],
                ),
                tri_normal_area(
                    group_pos[vert_group[t1.v[0]]],
                    group_pos[vert_group[t1.v[1]]],
                    group_pos[vert_group[t1.v[2]]],
                ),
            ) {
                (Some((n0, _)), Some((n1, _))) => dot3(n0, n1) < CREASE_COS_THRESHOLD,
                _ => false,
            }
        } else {
            false
        };
        if is_open || is_uv_seam || is_crease {
            let pa = group_pos[ga];
            let pb = group_pos[gb];
            let edge = sub3(pb, pa);
            let elen = len3(edge);
            if elen > 1e-12 {
                let (ti, _, _) = faces[0];
                let tri = tris[ti];
                let p0 = group_pos[vert_group[tri.v[0]]];
                let p1 = group_pos[vert_group[tri.v[1]]];
                let p2 = group_pos[vert_group[tri.v[2]]];
                if let Some((fnorm, _)) = tri_normal_area(p0, p1, p2) {
                    let wall = norm3(cross3(edge, fnorm));
                    if len3(wall) > 0.5 {
                        let d = -dot3(wall, pa);
                        let w = if is_open || is_uv_seam {
                            SEAM_WALL_WEIGHT
                        } else {
                            CREASE_WALL_WEIGHT
                        };
                        let q = Quadric::from_plane(wall[0], wall[1], wall[2], d, w);
                        quadrics[ga].add_assign(q);
                        quadrics[gb].add_assign(q);
                    }
                }
            }
        }
    }

    // 4. Seed priority queue with every unique spatial edge.
    let mut group_alive = vec![true; n_groups];
    let mut group_ver = vec![0_u32; n_groups];
    let mut heap: BinaryHeap<CollapseCandidate> = BinaryHeap::with_capacity(edge_faces.len());

    let eval_edge = |ga: usize,
                     gb: usize,
                     group_pos: &[[f64; 3]],
                     quadrics: &[Quadric],
                     group_is_seam: &[bool],
                     group_is_boundary: &[bool],
                     group_ver: &[u32]|
     -> Option<CollapseCandidate> {
        let pa = group_pos[ga];
        let pb = group_pos[gb];
        let q = quadrics[ga].add(quadrics[gb]);
        let a_locked = group_is_seam[ga] || group_is_boundary[ga];
        let b_locked = group_is_seam[gb] || group_is_boundary[gb];

        // Determine allowed placement modes:
        // - If both are interior: try optimal QEM point (clamped near edge), midpoint, pa, pb.
        // - One endpoint on a seam or boundary: snap to it to prevent seam drift.
        // - If both are seam/boundary: snap onto pa or pb (keeps UV chart border exact).
        let (mode, target_pos, target_t, cost) = if !a_locked && !b_locked {
            let mid = lerp3(pa, pb, 0.5);
            let mut best = (0_u8, pa, 0.0_f64, q.evaluate(pa));
            let c_b = q.evaluate(pb);
            if c_b < best.3 {
                best = (1, pb, 1.0, c_b);
            }
            let c_m = q.evaluate(mid);
            if c_m < best.3 {
                best = (2, mid, 0.5, c_m);
            }
            if let Some(opt) = q.solve_optimal() {
                let edge = sub3(pb, pa);
                let elen2 = dot3(edge, edge);
                let dist_mid = len3(sub3(opt, mid));
                if elen2 > 1e-16 && dist_mid <= elen2.sqrt() * 1.25 {
                    let t = (dot3(sub3(opt, pa), edge) / elen2).clamp(0.0, 1.0);
                    let c_opt = q.evaluate(opt);
                    if c_opt < best.3 {
                        best = (2, opt, t, c_opt);
                    }
                }
            }
            best
        } else if a_locked && !b_locked {
            (0, pa, 0.0, q.evaluate(pa))
        } else if !a_locked && b_locked {
            (1, pb, 1.0, q.evaluate(pb))
        } else {
            let ca = q.evaluate(pa);
            let cb = q.evaluate(pb);
            if ca <= cb {
                (0, pa, 0.0, ca)
            } else {
                (1, pb, 1.0, cb)
            }
        };

        Some(CollapseCandidate {
            cost,
            ga,
            gb,
            ver_a: group_ver[ga],
            ver_b: group_ver[gb],
            mode,
            target_pos,
            target_t,
        })
    };

    for &(ga, gb) in edge_faces.keys() {
        if let Some(cand) = eval_edge(
            ga,
            gb,
            &group_pos,
            &quadrics,
            &group_is_seam,
            &group_is_boundary,
            &group_ver,
        ) {
            heap.push(cand);
        }
    }

    // 5. Iterative UV-safe edge collapse loop.
    let mut neighbor_buf: Vec<usize> = Vec::with_capacity(32);
    while alive_tris > target_triangles {
        let Some(cand) = heap.pop() else {
            break;
        };
        if !group_alive[cand.ga]
            || !group_alive[cand.gb]
            || group_ver[cand.ga] != cand.ver_a
            || group_ver[cand.gb] != cand.ver_b
        {
            continue;
        }

        // Choose kept group vs removed group.
        let (keep_g, drop_g) = if cand.mode == 0 {
            (cand.ga, cand.gb)
        } else {
            (cand.gb, cand.ga)
        };

        // Only map vertices across a live triangle edge to keep UV seams intact.
        let mut v_map: Vec<(usize, usize)> = Vec::with_capacity(group_verts[drop_g].len());
        let mut uv_safe = true;
        for &vd in &group_verts[drop_g] {
            let mut partner: Option<usize> = None;
            let mut ambiguous = false;
            for &ti in &group_tris[drop_g] {
                let tri = tris[ti];
                if !tri.alive {
                    continue;
                }
                if tri.v[0] != vd && tri.v[1] != vd && tri.v[2] != vd {
                    continue;
                }
                for &v_other in &tri.v {
                    if vert_group[v_other] == keep_g {
                        match partner {
                            None => partner = Some(v_other),
                            Some(prev) if prev == v_other => {}
                            Some(_) => ambiguous = true,
                        }
                    }
                }
            }
            if ambiguous {
                uv_safe = false;
                break;
            }
            if let Some(vk) = partner {
                v_map.push((vd, vk));
            } else {
                // vd is not connected to keep_g in any triangle (non-adjacent UV chart at same pos)
                uv_safe = false;
                break;
            }
        }
        if !uv_safe {
            continue;
        }

        // Check normal flips & degenerate inversions for all surviving triangles on both groups.
        let new_pos = cand.target_pos;
        let mut flips = false;
        for &g_check in &[drop_g, keep_g] {
            for &ti in &group_tris[g_check] {
                let tri = tris[ti];
                if !tri.alive {
                    continue;
                }
                let g0 = vert_group[tri.v[0]];
                let g1 = vert_group[tri.v[1]];
                let g2 = vert_group[tri.v[2]];
                let has_keep = g0 == keep_g || g1 == keep_g || g2 == keep_g;
                let has_drop = g0 == drop_g || g1 == drop_g || g2 == drop_g;
                if has_keep && has_drop {
                    continue; // Triangle collapses away cleanly.
                }
                let p0 = group_pos[g0];
                let p1 = group_pos[g1];
                let p2 = group_pos[g2];
                let np0 = if g0 == drop_g || g0 == keep_g {
                    new_pos
                } else {
                    p0
                };
                let np1 = if g1 == drop_g || g1 == keep_g {
                    new_pos
                } else {
                    p1
                };
                let np2 = if g2 == drop_g || g2 == keep_g {
                    new_pos
                } else {
                    p2
                };
                let old_n = tri_normal_area(p0, p1, p2);
                let new_n = tri_normal_area(np0, np1, np2);
                match (old_n, new_n) {
                    (Some((on, _)), Some((nn, _))) => {
                        if dot3(on, nn) < MIN_NORMAL_DOT {
                            flips = true;
                            break;
                        }
                    }
                    (Some(_), None) => {
                        flips = true;
                        break;
                    }
                    _ => {}
                }
            }
            if flips {
                break;
            }
        }
        if flips {
            continue;
        }

        // Commit collapse: interpolate interior attributes when mode == 2.
        if cand.mode == 2 && group_verts[keep_g].len() == 1 && group_verts[drop_g].len() == 1 {
            let vk = group_verts[keep_g][0];
            let vd = group_verts[drop_g][0];
            // cand.target_t is along ga -> gb; keep_g == gb when mode == 2.
            let t = cand.target_t;
            uvs[vk] = [
                uvs[vd][0] * (1.0 - t) + uvs[vk][0] * t,
                uvs[vd][1] * (1.0 - t) + uvs[vk][1] * t,
            ];
            normals[vk] = norm3(lerp3(normals[vd], normals[vk], t));
        }

        group_pos[keep_g] = new_pos;
        for &vk in &group_verts[keep_g] {
            positions[vk] = new_pos;
        }
        let q_drop = quadrics[drop_g];
        quadrics[keep_g].add_assign(q_drop);
        group_is_seam[keep_g] |= group_is_seam[drop_g];
        group_is_boundary[keep_g] |= group_is_boundary[drop_g];
        group_alive[drop_g] = false;
        group_ver[keep_g] = group_ver[keep_g].wrapping_add(1);

        // Rewrite triangles incident to drop_g.
        let drop_tri_list = std::mem::take(&mut group_tris[drop_g]);
        for ti in drop_tri_list {
            if !tris[ti].alive {
                continue;
            }
            for slot in &mut tris[ti].v {
                if vert_group[*slot] == drop_g
                    && let Some(&(_, kept)) = v_map.iter().find(|&&(dropped, _)| dropped == *slot)
                {
                    *slot = kept;
                }
            }
            let g0 = vert_group[tris[ti].v[0]];
            let g1 = vert_group[tris[ti].v[1]];
            let g2 = vert_group[tris[ti].v[2]];
            if g0 == g1 || g1 == g2 || g2 == g0 {
                tris[ti].alive = false;
                alive_tris -= 1;
            } else {
                group_tris[keep_g].push(ti);
            }
        }
        // Compact dead triangles from keep_g's adjacency list.
        group_tris[keep_g].retain(|&ti| {
            if !tris[ti].alive {
                return false;
            }
            let g0 = vert_group[tris[ti].v[0]];
            let g1 = vert_group[tris[ti].v[1]];
            let g2 = vert_group[tris[ti].v[2]];
            if g0 == g1 || g1 == g2 || g2 == g0 {
                tris[ti].alive = false;
                alive_tris -= 1;
                false
            } else {
                true
            }
        });

        // Push updated candidates for all surviving spatial neighbors of keep_g.
        neighbor_buf.clear();
        for &ti in &group_tris[keep_g] {
            let tri = tris[ti];
            for &v in &tri.v {
                let ng = vert_group[v];
                if ng != keep_g && group_alive[ng] && !neighbor_buf.contains(&ng) {
                    neighbor_buf.push(ng);
                }
            }
        }
        for &ng in &neighbor_buf {
            let (a, b) = if keep_g < ng {
                (keep_g, ng)
            } else {
                (ng, keep_g)
            };
            if let Some(c) = eval_edge(
                a,
                b,
                &group_pos,
                &quadrics,
                &group_is_seam,
                &group_is_boundary,
                &group_ver,
            ) {
                heap.push(c);
            }
        }
    }

    // 6. Compact surviving vertices & rebuild smooth area-weighted normals + tangents.
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let mut out_positions: Vec<[f32; 3]> = Vec::new();
    let mut out_uvs: Vec<[f32; 2]> = Vec::new();
    let mut out_indices: Vec<u32> = Vec::with_capacity(alive_tris * 3);

    for tri in &tris {
        if !tri.alive {
            continue;
        }
        let mut idx = [0_u32; 3];
        for (k, &vi) in tri.v.iter().enumerate() {
            let new_i = *remap.entry(vi).or_insert_with(|| {
                let id = out_positions.len() as u32;
                let p = positions[vi];
                out_positions.push([p[0] as f32, p[1] as f32, p[2] as f32]);
                let u = uvs[vi];
                out_uvs.push([u[0] as f32, u[1] as f32]);
                id
            });
            idx[k] = new_i;
        }
        if idx[0] != idx[1] && idx[1] != idx[2] && idx[2] != idx[0] {
            out_indices.extend_from_slice(&idx);
        }
    }

    let out_n = out_positions.len();
    let out_normals = recompute_smooth_normals(&out_positions, &out_indices);
    let out_tangents = compute_tangents(&out_positions, &out_normals, &out_uvs, &out_indices);
    debug_assert_eq!(out_normals.len(), out_n);
    debug_assert_eq!(out_tangents.len(), out_n);

    RigidMesh {
        positions: out_positions,
        normals: out_normals,
        tangents: out_tangents,
        uvs: out_uvs,
        indices: out_indices,
        base_colour: mesh.base_colour.clone(),
        base_colour_factor: mesh.base_colour_factor,
        normal_map: mesh.normal_map.clone(),
        metallic_roughness: mesh.metallic_roughness.clone(),
        metallic_factor: mesh.metallic_factor,
        roughness_factor: mesh.roughness_factor,
        normal_scale: mesh.normal_scale,
        occlusion_map: mesh.occlusion_map.clone(),
        occlusion_strength: mesh.occlusion_strength,
        emissive_map: mesh.emissive_map.clone(),
        emissive_factor: mesh.emissive_factor,
    }
}

/// Decimates a static PBR weapon GLB to approximately `target_triangles` and packs a self-contained
/// 4-byte-aligned glTF 2.0 GLB preserving all PBR textures and factors.
pub fn decimate_weapon_glb(bytes: &[u8], target_triangles: usize) -> Result<Vec<u8>, RigError> {
    let mesh = RigidMesh::from_glb(bytes)?;
    let decimated = decimate_rigid_mesh(&mesh, target_triangles);
    pack_rigid_mesh_glb(&decimated)
}

fn recompute_smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let n = positions.len();
    let mut accum = vec![[0.0_f64; 3]; n];
    // Weld spatial positions so UV-seam twins share smooth shading across the seam.
    let mut pos_map: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::with_capacity(n);
    for (i, p) in positions.iter().enumerate() {
        let key = (
            (f64::from(p[0]) * WELD_SCALE).round() as i64,
            (f64::from(p[1]) * WELD_SCALE).round() as i64,
            (f64::from(p[2]) * WELD_SCALE).round() as i64,
        );
        pos_map.entry(key).or_default().push(i);
    }

    for tri in indices.as_chunks::<3>().0 {
        let i0 = tri[0] as usize;
        let i1 = tri[1] as usize;
        let i2 = tri[2] as usize;
        let p0 = to_f64(positions[i0]);
        let p1 = to_f64(positions[i1]);
        let p2 = to_f64(positions[i2]);
        let c = cross3(sub3(p1, p0), sub3(p2, p0));
        for idx in [i0, i1, i2] {
            accum[idx][0] += c[0];
            accum[idx][1] += c[1];
            accum[idx][2] += c[2];
        }
    }

    let mut out = vec![[0.0_f32, 1.0, 0.0]; n];
    for group in pos_map.values() {
        let mut sum = [0.0_f64; 3];
        for &i in group {
            sum[0] += accum[i][0];
            sum[1] += accum[i][1];
            sum[2] += accum[i][2];
        }
        let unit = norm3(sum);
        let nf = if len3(unit) > 0.5 {
            [unit[0] as f32, unit[1] as f32, unit[2] as f32]
        } else {
            [0.0, 1.0, 0.0]
        };
        for &i in group {
            out[i] = nf;
        }
    }
    out
}

fn compute_tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    let n = positions.len();
    let mut tan1 = vec![[0.0_f64; 3]; n];
    let mut tan2 = vec![[0.0_f64; 3]; n];
    for tri in indices.as_chunks::<3>().0 {
        let i0 = tri[0] as usize;
        let i1 = tri[1] as usize;
        let i2 = tri[2] as usize;
        let p0 = to_f64(positions[i0]);
        let p1 = to_f64(positions[i1]);
        let p2 = to_f64(positions[i2]);
        let w0 = [f64::from(uvs[i0][0]), f64::from(uvs[i0][1])];
        let w1 = [f64::from(uvs[i1][0]), f64::from(uvs[i1][1])];
        let w2 = [f64::from(uvs[i2][0]), f64::from(uvs[i2][1])];

        let e1 = sub3(p1, p0);
        let e2 = sub3(p2, p0);
        let s1 = w1[0] - w0[0];
        let t1 = w1[1] - w0[1];
        let s2 = w2[0] - w0[0];
        let t2 = w2[1] - w0[1];
        let denom = s1 * t2 - s2 * t1;
        if denom.abs() < 1e-12 {
            continue;
        }
        let r = 1.0 / denom;
        let sdir = [
            (t2 * e1[0] - t1 * e2[0]) * r,
            (t2 * e1[1] - t1 * e2[1]) * r,
            (t2 * e1[2] - t1 * e2[2]) * r,
        ];
        let tdir = [
            (s1 * e2[0] - s2 * e1[0]) * r,
            (s1 * e2[1] - s2 * e1[1]) * r,
            (s1 * e2[2] - s2 * e1[2]) * r,
        ];
        for idx in [i0, i1, i2] {
            for k in 0..3 {
                tan1[idx][k] += sdir[k];
                tan2[idx][k] += tdir[k];
            }
        }
    }

    let mut out = vec![[1.0_f32, 0.0, 0.0, 1.0]; n];
    for i in 0..n {
        let nv = to_f64(normals[i]);
        let t = tan1[i];
        let dot_nt = dot3(nv, t);
        let ortho = [
            t[0] - nv[0] * dot_nt,
            t[1] - nv[1] * dot_nt,
            t[2] - nv[2] * dot_nt,
        ];
        let l = len3(ortho);
        if l > 1e-10 {
            let u = [ortho[0] / l, ortho[1] / l, ortho[2] / l];
            let handed = if dot3(cross3(nv, u), tan2[i]) < 0.0 {
                -1.0_f32
            } else {
                1.0_f32
            };
            out[i] = [u[0] as f32, u[1] as f32, u[2] as f32, handed];
        }
    }
    out
}

fn to_f64(v: [f32; 3]) -> [f64; 3] {
    [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])]
}
fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        a[0] * (1.0 - t) + b[0] * t,
        a[1] * (1.0 - t) + b[1] * t,
        a[2] * (1.0 - t) + b[2] * t,
    ]
}
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}
fn norm3(a: [f64; 3]) -> [f64; 3] {
    let l = len3(a);
    if l > 1e-12 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0, 0.0, 0.0]
    }
}
fn tri_normal_area(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3]) -> Option<([f64; 3], f64)> {
    let c = cross3(sub3(p1, p0), sub3(p2, p0));
    let l = len3(c);
    if l > 1e-14 {
        Some(([c[0] / l, c[1] / l, c[2] / l], 0.5 * l))
    } else {
        None
    }
}
