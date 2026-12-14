//! Lightweight collision geometry for the rigid mesh in the creator.
//! Build in object space once, then transform only the occupied slices.
use super::{BodyRigFrame, add, dot, lerp3, scale3, sub};
use df_rig::{Mat4, Vec3};

/// Kept in sync with the final array in the shader simulation uniform.
pub const SLICES: usize = 24;

#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

impl Bounds {
    const EMPTY: Self = Self {
        min: [f32::INFINITY; 3],
        max: [f32::NEG_INFINITY; 3],
    };
    fn include(&mut self, p: [f32; 3]) {
        for (i, v) in p.into_iter().enumerate() {
            self.min[i] = self.min[i].min(v);
            self.max[i] = self.max[i].max(v);
        }
    }
}

/// Per-mesh profile. Each slice covers the clipped portions of all triangles
/// crossing its two end planes, including long faces without nearby vertices.
#[derive(Debug)]
pub struct PropProfile(Vec<Bounds>);

impl PropProfile {
    #[must_use]
    pub fn new(positions: &[[f32; 3]], indices: &[u32]) -> Self {
        let mut all = Bounds::EMPTY;
        for &i in indices {
            all.include(positions[i as usize]);
        }
        let size = sub(all.max, all.min);
        let axis = (0..3)
            .max_by(|&a, &b| size[a].total_cmp(&size[b]))
            .unwrap_or(0);
        if size[axis] <= 1e-6 {
            return Self(Vec::new());
        }
        let start = all.min[axis];
        let step = size[axis] / SLICES as f32;
        let index = |v: f32| (((v - start) / step) as usize).min(SLICES - 1);
        let mut cells = [Bounds::EMPTY; SLICES];
        for face in indices.as_chunks::<3>().0 {
            let tri = face.map(|i| positions[i as usize]);
            for k in 0..3 {
                let (mut a, mut b) = (tri[k], tri[(k + 1) % 3]);
                if a[axis] > b[axis] {
                    std::mem::swap(&mut a, &mut b);
                }
                let left = index(a[axis]);
                let right = index(b[axis]);
                cells[left].include(a);
                cells[right].include(b);
                for j in left + 1..=right {
                    let t = (start + j as f32 * step - a[axis]) / (b[axis] - a[axis]);
                    let p = lerp3(a, b, t.clamp(0.0, 1.0));
                    cells[j - 1].include(p);
                    cells[j].include(p);
                }
            }
        }
        Self(
            cells
                .into_iter()
                .filter(|c| c.min[axis] <= c.max[axis])
                .collect(),
        )
    }
}

/// Current and previous world center, followed by half extents along the
/// posed chest axes. The uniform uses three aligned vec4s per slice.
#[derive(Debug, Clone, Copy, Default)]
pub struct PropContacts {
    pub count: usize,
    pub slices: [[[f32; 4]; 3]; SLICES],
}

impl BodyRigFrame {
    pub fn fit_prop(&mut self, profile: &PropProfile, now: Mat4, before: Mat4) {
        let axes = [self.right, self.torso_up(), self.forward];
        let mut contacts = PropContacts::default();
        for bounds in &profile.0 {
            let center = Vec3::from_array(scale3(add(bounds.min, bounds.max), 0.5));
            let half = scale3(sub(bounds.max, bounds.min), 0.5);
            let [x, y, z] = now.transform_point(center).to_array();
            let [u, v, w] = before.transform_point(center).to_array();
            let [dx, dy, dz] = axes.map(|axis| {
                let local = now.transform_vector_transpose(Vec3::from_array(axis));
                dot(local.to_array().map(f32::abs), half)
            });
            contacts.slices[contacts.count] = [[x, y, z, 0.0], [u, v, w, 0.0], [dx, dy, dz, 0.0]];
            contacts.count += 1;
        }
        self.prop = contacts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_faces_cover_every_slice_including_both_ends() {
        let profile = PropProfile::new(
            &[[-1.0, -0.04, 0.0], [1.0, -0.04, 0.0], [1.0, 0.04, 0.0]],
            &[0, 1, 2],
        );
        assert_eq!(profile.0.len(), SLICES);
        assert_eq!(profile.0[0].min[0], -1.0);
        assert_eq!(profile.0[SLICES - 1].max[0], 1.0);
        for pair in profile.0.windows(2) {
            assert_eq!(pair[0].max[0], pair[1].min[0]);
        }
        assert!(profile.0[1].max[1] < profile.0[SLICES - 1].max[1]);
    }

    #[test]
    fn transformed_contacts_follow_rotation_scale_motion_and_removal() {
        let mut rig = BodyRigFrame::standing_default([0.0; 3], 0.0, 1.7);
        let profile = PropProfile::new(
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.1, 0.0]],
            &[0, 1, 2],
        );
        let m = Mat4([
            0.0, 2.0, 0.0, 0.0, -3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.5, 0.0, 1.0,
        ]);
        rig.fit_prop(&profile, m, Mat4::IDENTITY);
        let [now, prev, half] = rig.prop.slices[SLICES - 1];
        assert!((now[0] - 0.85).abs() < 1e-5);
        assert!((now[1] + half[1] - 2.5).abs() < 1e-5);
        assert!((half[0] - 0.15).abs() < 1e-5);
        assert!((now[1] - 0.5 - 2.0 * prev[0]).abs() < 1e-5);
        rig.fit_prop(&PropProfile::new(&[], &[]), m, m);
        assert_eq!(rig.prop.count, 0);
        assert_eq!(rig.prop.slices[0], [[0.0; 4]; 3]);
    }
}
