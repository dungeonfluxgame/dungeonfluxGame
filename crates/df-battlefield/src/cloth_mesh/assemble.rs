//! Batched garment mesh assembly, NeDO rest geometry/CSR packing, and material uniforms.

use std::collections::{BTreeMap, BTreeSet};

use super::fabric::{GarmentKind, GarmentSpec};
use super::pattern::{
    FORM_SIZE, Guide, build_cape, build_mantle, build_sash, build_scarf, build_tabard,
};
use super::rig::{BodyRigFrame, PinAnchor, PinBinding, cross, dot, length, normalize_or, sub};
use super::wardrobe::Cut;

/// Base separation from the moving character surface, in metres.
pub const DEFAULT_CLEARANCE: f32 = 0.012;
/// Initial separation of the scarf and cape, in metres.
pub const DEFAULT_GAP: f32 = 0.018;
/// Maximum simultaneous garment slots in `cloth_render.wgsl`'s uniform table.
pub const MAX_GARMENTS: usize = 8;
/// Ordered contact layers plus the current posed surface appended to the pin data.
pub const CONTACT_WORDS: usize = 5 + FORM_SIZE;

/// Batched garments with precomputed NeDO rest geometry and GPU CSR tables.
#[derive(Debug, Clone)]
pub struct ClothSimMesh {
    guides: Vec<Guide>,
    layers: [[f32; 4]; 5],
    /// First cape vertex and count, both zero when the cape is absent.
    pub cape_range: [u32; 2],
    pub vertex_count: u32,
    pub face_count: u32,
    pub hinge_count: u32,
    pub initial_positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub pins: Vec<PinBinding>,
    /// Packed read-only topology buffer (`mesh_topo` in `cloth_sim.wgsl`).
    pub mesh_topo: Vec<u32>,
    /// Packed read-only geometry/material buffer (`mesh_geom` in `cloth_sim.wgsl`).
    pub mesh_geom: Vec<f32>,
    /// Word offsets inside `mesh_topo` and `mesh_geom` passed via `SimParams`.
    pub offsets: ClothBufferOffsets,
    /// Per-garment specs ordered by garment slot index (`0..garment_specs.len()`).
    pub garment_specs: Vec<GarmentSpec>,
}

#[derive(Debug, Clone, Copy)]
pub struct ClothBufferOffsets {
    pub tri_ptr_off: u32,
    pub tri_inc_off: u32,
    pub faces_off: u32,
    pub hinge_ptr_off: u32,
    pub hinge_inc_off: u32,
    pub hinges_off: u32,
    pub nbr_ptr_off: u32,
    pub nbr_ids_off: u32,
    pub pin_meta_off: u32,
    pub face_dm_off: u32,
    pub hinge_weight_off: u32,
    pub uv_mat_off: u32,
    pub garment_phys_off: u32,
}

impl ClothSimMesh {
    /// Builds one batched NeDO cloth mesh combining all enabled garments in `wardrobe`, fitted to
    /// `rig`. Returns `None` if no garments are enabled.
    #[must_use]
    pub fn build(wardrobe: &[GarmentSpec], rig: &BodyRigFrame) -> Option<Self> {
        let mut builder = MeshAssembler::default();
        let mut active_specs = Vec::new();

        for spec in wardrobe.iter().filter(|g| g.enabled) {
            if active_specs.len() >= MAX_GARMENTS {
                break;
            }
            let garment_slot = active_specs.len() as u32;
            active_specs.push(*spec);
            let first = builder.positions.len();
            match spec.kind {
                GarmentKind::Cape => build_cape(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Scarf => build_scarf(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Mantle => build_mantle(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Tabard => build_tabard(&mut builder, rig, *spec, garment_slot),
                GarmentKind::Sash => build_sash(&mut builder, rig, *spec, garment_slot),
            }
            builder.layers[spec.kind.contact_slot()] =
                [first as f32, builder.positions.len() as f32, 0.0, 0.0];
        }

        if builder.positions.is_empty() || builder.faces.is_empty() {
            return None;
        }
        Some(builder.finalize(active_specs))
    }

    /// Exact targets on sewn seams and animated travel guides on free vertices.
    #[must_use]
    pub fn evaluate_pin_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
    ) -> Vec<[f32; 4]> {
        self.guides
            .iter()
            .map(|guide| guide.target(rig, clearance, gap))
            .collect()
    }

    /// Single GPU update for attachment targets and the ordered contact layers.
    #[must_use]
    pub fn simulation_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
    ) -> Vec<[f32; 4]> {
        let mut values = Vec::new();
        self.fill_targets(rig, clearance, gap, &mut values);
        values
    }

    pub fn fill_targets(
        &self,
        rig: &BodyRigFrame,
        clearance: f32,
        gap: f32,
        values: &mut Vec<[f32; 4]>,
    ) {
        values.clear();
        values.reserve(self.guides.len() + CONTACT_WORDS);
        values.extend(self.guides.iter().map(|g| g.target(rig, clearance, gap)));
        values.extend(self.layers);
        rig.append_surface(values);
        debug_assert_eq!(values.len(), self.guides.len() + CONTACT_WORDS);
    }

    /// Packs the per-garment PBR shading uniform (`768` bytes = `8 * 96` bytes) for
    /// `cloth_render.wgsl`.
    #[must_use]
    pub fn pack_material_uniform(&self) -> [u8; MAX_GARMENTS * 96] {
        let mut bytes = [0_u8; MAX_GARMENTS * 96];
        for (slot, spec) in self.garment_specs.iter().enumerate().take(MAX_GARMENTS) {
            let sh = spec.fabric.shading();
            // The panels all use normalized UVs. A nominal panel size keeps
            // yarn spacing close between broad capes and narrow ribbons.
            let (width, length) = match spec.kind {
                GarmentKind::Cape => match spec.cut {
                    Cut::Ranger => (0.57, 0.80),
                    Cut::Oracle => (0.89, 1.20),
                    _ => (0.64, 1.16),
                },
                GarmentKind::Scarf => (0.11, 0.67),
                GarmentKind::Mantle => (0.71, 0.51),
                GarmentKind::Sash => (0.067, 0.5),
                GarmentKind::Tabard => match spec.cut {
                    Cut::Scout => (0.90, 0.59),
                    Cut::Duelist | Cut::Warden => (0.98, 1.0),
                    _ => (0.27, 0.57),
                },
            };
            let sheen = [
                spec.colour[0] * 0.85 + 0.15,
                spec.colour[1] * 0.85 + 0.15,
                spec.colour[2] * 0.85 + 0.15,
            ];
            let vals = [
                spec.colour[0],
                spec.colour[1],
                spec.colour[2],
                sh.roughness,
                sheen[0],
                sheen[1],
                sheen[2],
                sh.sheen_strength,
                spec.trim_colour[0],
                spec.trim_colour[1],
                spec.trim_colour[2],
                sh.trim_width * 0.22,
                sh.metallic,
                sh.weave_freq,
                sh.weave_depth,
                sh.subsurface,
                f32::from(sh.textile),
                width * spec.width_scale,
                length * spec.length_scale,
                if spec.kind == GarmentKind::Tabard && spec.cut == Cut::Warden {
                    1.
                } else {
                    0.
                },
                spec.surface[0],
                spec.surface[1],
                spec.surface[2],
                spec.surface[3],
            ];
            let base = slot * 96;
            for (k, v) in vals.iter().enumerate() {
                bytes[base + k * 4..base + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        bytes
    }
}

#[derive(Default)]
pub(super) struct MeshAssembler {
    layers: [[f32; 4]; 5],
    pub(super) guides: Vec<Guide>,
    pub(super) cape_range: [u32; 2],
    pub(super) positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    garment_ids: Vec<u32>,
    pinned: Vec<bool>,
    pin_weights: Vec<f32>,
    pins: Vec<PinBinding>,
    faces: Vec<[u32; 3]>,
}

impl MeshAssembler {
    pub(super) fn add_vertex(
        &mut self,
        pos: [f32; 3],
        uv: [f32; 2],
        garment_id: u32,
        pin: Option<(PinAnchor, [f32; 3])>,
        pin_weight: f32,
    ) -> u32 {
        let idx = self.positions.len() as u32;
        self.positions.push(pos);
        self.uvs.push(uv);
        self.garment_ids.push(garment_id);
        self.pin_weights.push(pin_weight);
        if let Some((anchor, local_offset)) = pin {
            self.pinned.push(true);
            self.pins.push(PinBinding {
                vertex_index: idx,
                anchor,
                local_offset,
            });
        } else {
            self.pinned.push(false);
        }
        idx
    }

    pub(super) fn add_quad(&mut self, v00: u32, v10: u32, v01: u32, v11: u32, flip_diag: bool) {
        if flip_diag {
            self.faces.push([v00, v10, v11]);
            self.faces.push([v00, v11, v01]);
        } else {
            self.faces.push([v00, v10, v01]);
            self.faces.push([v10, v11, v01]);
        }
    }

    fn finalize(self, garment_specs: Vec<GarmentSpec>) -> ClothSimMesh {
        let n = self.positions.len();
        let f_count = self.faces.len();

        // 1. Precompute exact NeDO triangle rest geometry: dm_inverse, area, vertex_area.
        let mut face_dm_area = Vec::with_capacity(f_count * 5);
        let mut vertex_area = vec![0.0_f32; n];
        let mut vert_tris: Vec<Vec<u32>> = vec![Vec::new(); n];
        // Map undirected edge (lo, hi) -> list of (face_idx, opposite_vertex) for bending hinges.
        let mut edge_faces: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
        let mut adj: Vec<BTreeSet<u32>> = (0..n)
            .map(|i| {
                let mut set = BTreeSet::new();
                // NeDO MeshGraph always includes self-loop on every vertex!
                set.insert(i as u32);
                set
            })
            .collect();

        for (f_idx, &[i0, i1, i2]) in self.faces.iter().enumerate() {
            let p0 = self.positions[i0 as usize];
            let p1 = self.positions[i1 as usize];
            let p2 = self.positions[i2 as usize];
            let first = sub(p1, p0);
            let second = sub(p2, p0);
            let cr = cross(first, second);
            let area = (0.5 * length(cr)).max(1e-8);

            // Orthonormal 2D rest triangle frame matching vendor/nedo/nedo/model.py lines 85-87.
            let basis0 = normalize_or(first, [1.0, 0.0, 0.0]);
            let face_n = normalize_or(cr, [0.0, 0.0, 1.0]);
            let basis1 = normalize_or(cross(face_n, basis0), [0.0, 1.0, 0.0]);
            let dm00 = dot(basis0, first);
            let dm01 = dot(basis0, second);
            let dm10 = dot(basis1, first);
            let dm11 = dot(basis1, second);
            let det = (dm00 * dm11 - dm01 * dm10).max(1e-10);
            let inv00 = dm11 / det;
            let inv01 = -dm01 / det;
            let inv10 = -dm10 / det;
            let inv11 = dm00 / det;
            // Store in exact order read by stretching_grad_corner: (dm00, dm10, dm01, dm11, area).
            face_dm_area.extend_from_slice(&[inv00, inv10, inv01, inv11, area]);

            for (corner, &vid) in [i0, i1, i2].iter().enumerate() {
                vertex_area[vid as usize] += area / 3.0;
                vert_tris[vid as usize].push(((f_idx as u32) << 2) | (corner as u32));
            }
            for &(a, b, opp) in &[(i0, i1, i2), (i1, i2, i0), (i2, i0, i1)] {
                let key = if a < b { (a, b) } else { (b, a) };
                edge_faces.entry(key).or_default().push((f_idx as u32, opp));
                adj[a as usize].insert(b);
                adj[b as usize].insert(a);
            }
        }

        // 2. Build dihedral bending hinges [opp0, opp1, shared0, shared1] matching NeDO.
        let mut hinges: Vec<[u32; 4]> = Vec::new();
        let mut hinge_weight: Vec<f32> = Vec::new();
        let mut vert_hinges: Vec<Vec<u32>> = vec![Vec::new(); n];
        for ((e0, e1), owners) in &edge_faces {
            if owners.len() == 2 {
                let h_idx = hinges.len() as u32;
                let opp0 = owners[0].1;
                let opp1 = owners[1].1;
                let hinge = [opp0, opp1, *e0, *e1];
                let rest_len = length(sub(
                    self.positions[*e1 as usize],
                    self.positions[*e0 as usize],
                ));
                let g_id = self.garment_ids[*e0 as usize] as usize;
                let edge_ke = garment_specs
                    .get(g_id)
                    .map_or(1e-3, |s| s.fabric.physics().edge_ke);
                hinges.push(hinge);
                hinge_weight.push(edge_ke * rest_len);
                for (corner, &vid) in hinge.iter().enumerate() {
                    vert_hinges[vid as usize].push((h_idx << 2) | (corner as u32));
                }
            }
        }

        // 3. Pack CSR tables into single read-only `mesh_topo: Vec<u32>`.
        let mut mesh_topo: Vec<u32> = Vec::new();
        let tri_ptr_off = mesh_topo.len() as u32;
        let mut cur = 0u32;
        mesh_topo.push(0);
        for list in &vert_tris {
            cur += list.len() as u32;
            mesh_topo.push(cur);
        }
        let tri_inc_off = mesh_topo.len() as u32;
        for list in &vert_tris {
            mesh_topo.extend_from_slice(list);
        }
        let faces_off = mesh_topo.len() as u32;
        let mut indices = Vec::with_capacity(f_count * 3);
        for &[a, b, c] in &self.faces {
            mesh_topo.extend_from_slice(&[a, b, c]);
            indices.extend_from_slice(&[a, b, c]);
        }
        let hinge_ptr_off = mesh_topo.len() as u32;
        cur = 0;
        mesh_topo.push(0);
        for list in &vert_hinges {
            cur += list.len() as u32;
            mesh_topo.push(cur);
        }
        let hinge_inc_off = mesh_topo.len() as u32;
        for list in &vert_hinges {
            mesh_topo.extend_from_slice(list);
        }
        let hinges_off = mesh_topo.len() as u32;
        for h in &hinges {
            mesh_topo.extend_from_slice(h);
        }
        let nbr_ptr_off = mesh_topo.len() as u32;
        cur = 0;
        mesh_topo.push(0);
        for set in &adj {
            cur += set.len() as u32;
            mesh_topo.push(cur);
        }
        let nbr_ids_off = mesh_topo.len() as u32;
        for set in &adj {
            for &nbr in set {
                mesh_topo.push(nbr);
            }
        }
        let pin_meta_off = mesh_topo.len() as u32;
        for i in 0..n {
            let bit = u32::from(self.pinned[i]);
            mesh_topo.push(bit | self.guides[i].face_bits() | (self.garment_ids[i] << 8));
        }

        // 4. Pack read-only `mesh_geom: Vec<f32>`.
        let mut mesh_geom: Vec<f32> = Vec::new();
        // Vertex masses at offset 0..n
        for (i, area) in vertex_area.iter().enumerate() {
            let g_id = self.garment_ids[i] as usize;
            let density = garment_specs
                .get(g_id)
                .map_or(0.2, |s| s.fabric.physics().density);
            mesh_geom.push((area * density).max(1e-5));
        }
        let face_dm_off = mesh_geom.len() as u32;
        mesh_geom.extend_from_slice(&face_dm_area);
        let hinge_weight_off = mesh_geom.len() as u32;
        mesh_geom.extend_from_slice(&hinge_weight);
        let uv_mat_off = mesh_geom.len() as u32;
        for i in 0..n {
            mesh_geom.extend_from_slice(&[
                self.uvs[i][0],
                self.uvs[i][1],
                self.garment_ids[i] as f32,
                self.pin_weights[i],
            ]);
        }
        let garment_phys_off = mesh_geom.len() as u32;
        for spec in &garment_specs {
            let p = spec.fabric.physics();
            let bulk = p.tri_ka + p.tri_ke;
            // Exact NeDO C^1 extension slope at det = 1e-20
            // (vendor/nedo/nedo/energy/physical.py:39).
            let slope = (bulk * (1e-10 - 1.0) - p.tri_ke) / 2e-10;
            mesh_geom.extend_from_slice(&[
                p.tri_ke,
                bulk,
                slope,
                0.55,                       // bend_scale (supple thin fabric folds)
                spec.kind.layer_offset_m(), // physical shell offset above body colliders
                p.wind_scale,
                spec.kind.depth_bias_m(), // deterministic render depth layering bias
                0.0,
            ]);
        }

        ClothSimMesh {
            vertex_count: n as u32,
            face_count: f_count as u32,
            hinge_count: hinges.len() as u32,
            guides: self.guides,
            layers: self.layers,
            cape_range: self.cape_range,
            initial_positions: self.positions,
            indices,
            pins: self.pins,
            mesh_topo,
            mesh_geom,
            offsets: ClothBufferOffsets {
                tri_ptr_off,
                tri_inc_off,
                faces_off,
                hinge_ptr_off,
                hinge_inc_off,
                hinges_off,
                nbr_ptr_off,
                nbr_ids_off,
                pin_meta_off,
                face_dm_off,
                hinge_weight_off,
                uv_mat_off,
                garment_phys_off,
            },
            garment_specs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloth_mesh::fabric::FabricPreset;
    use crate::cloth_mesh::wardrobe::Wardrobe;

    #[test]
    fn warden_border_is_bound_to_the_cut_and_keeps_the_selected_trim() {
        let rig = BodyRigFrame::standing_default([0.; 3], 0., 1.75);
        let mut wardrobe = Wardrobe::default();
        for item in &mut wardrobe.worn {
            item.enabled = false;
        }
        for cut in [Cut::Scout, Cut::Warden, Cut::Duelist, Cut::Classic] {
            wardrobe.equip(3, Some(cut));
            wardrobe.worn[3].surface[3] = 0.38;
            let mesh = ClothSimMesh::build(&wardrobe.worn, &rig).unwrap();
            let bytes = mesh.pack_material_uniform();
            let read = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
            assert_eq!(read(76), if cut == Cut::Warden { 1. } else { 0. });
            assert_eq!(read(92), 0.38);
        }
    }

    #[test]
    fn material_slots_keep_textile_ids_and_surface_controls_independent() {
        let rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let mut mesh = ClothSimMesh::build(&GarmentSpec::default_wardrobe(), &rig).expect("mesh");
        let defaults = mesh.pack_material_uniform();
        let sliders = [0.55, 1.75, 0.15, 0.0];
        for (id, preset) in FabricPreset::ALL.into_iter().enumerate() {
            mesh.garment_specs[1].fabric = preset;
            mesh.garment_specs[1].surface = sliders;
            let bytes = mesh.pack_material_uniform();
            let read = |offset| {
                f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("uniform word"))
            };
            assert_eq!(&defaults[..96], &bytes[..96]);
            assert_eq!(&defaults[192..], &bytes[192..]);
            assert_eq!(read(96 + 64), id as f32);
            for (i, expected) in sliders.into_iter().enumerate() {
                assert_eq!(read(96 + 80 + 4 * i), expected);
            }
        }
    }

    #[test]
    fn all_five_garments_build_valid_nedo_rest_geometry_and_csr_graphs() {
        let rig = BodyRigFrame::standing_default([0.0, 0.0, 0.0], 0.0, 1.75);
        let mut wardrobe = GarmentSpec::default_wardrobe();
        for g in &mut wardrobe {
            g.enabled = true;
        }
        let mesh = ClothSimMesh::build(&wardrobe, &rig).expect("mesh built");
        assert!(mesh.vertex_count > 1600 && mesh.vertex_count < 2500);
        assert!(mesh.face_count > 1000);
        assert!(mesh.hinge_count > 1000);
        assert!(!mesh.pins.is_empty());
        assert!(mesh.mesh_geom.iter().all(|v| v.is_finite()));
        // Every vertex has at least 1 neighbor (its own self-loop).
        let n = mesh.vertex_count as usize;
        let ptr_off = mesh.offsets.nbr_ptr_off as usize;
        for i in 0..n {
            let start = mesh.mesh_topo[ptr_off + i];
            let end = mesh.mesh_topo[ptr_off + i + 1];
            assert!(end > start, "vertex {i} missing self-loop neighbor");
        }
        // Pin evaluation returns finite world coordinates.
        let pins = mesh.evaluate_pin_targets(&rig, DEFAULT_CLEARANCE, DEFAULT_GAP);
        assert_eq!(pins.len(), n);
        assert!(pins.iter().flatten().all(|v| v.is_finite()));
    }
}
