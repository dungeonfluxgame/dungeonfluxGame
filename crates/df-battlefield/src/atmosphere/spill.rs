//! Small set of world-space light sources for the existing atmospheric resolve.
//! Use the current VFX geometry so launch, impact, pause, replay and expiry
//! agree exactly, including the creator's slowed clock.
use crate::vfx::{Family, MAX_FAMILIES, Shader};
use crate::vfx_shapes::{Expand, Mask, VfxVertex};

pub(crate) type Tints = [[f32; 3]; MAX_FAMILIES];

/// Linear light biased towards the saturated envelope rather than the hot core.
pub(crate) fn tint(family: &Family) -> [f32; 3] {
    if family.shader == Shader::Physical {
        return [0.0; 3];
    }
    let c: [f32; 3] = std::array::from_fn(|i| family.edge[i] * 0.78 + family.core[i] * 0.22);
    let peak = c.into_iter().fold(0.6_f32, f32::max);
    c.map(|v| (v / peak).clamp(0.0, 1.0))
}

/// Each entry is two WGSL vectors, position and radius then tint and gain.
/// Zero radius terminates the list. Empty frames never inherit old lights.
#[derive(Default, Clone, Copy)]
pub(crate) struct Lights([[f32; 8]; 4]);

impl Lights {
    pub(crate) fn active(&self) -> bool {
        self.0[0][3] > 0.0
    }

    pub(crate) fn pack(&self, bytes: &mut [u8]) {
        debug_assert_eq!(bytes.len(), 128);
        for (slot, value) in bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.0.as_flattened())
        {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    }

    pub(crate) fn collect(vertices: &[VfxVertex], colours: &Tints) -> Self {
        let mut lights = Self::default();
        for (i, v) in vertices.iter().enumerate() {
            // Only the first lower UV corner of a billboard/decal or beam.
            // Triangle fans may occur between quads, so a fixed stride is unsafe.
            if v[9] != 0.0 || v[10] != 0.0 || v[15] <= 0.0 {
                continue;
            }
            let Some(&[r, g, b]) = colours.get(v[11] as usize) else {
                continue;
            };
            let mask = v[12] as u32;
            let mode = v[8] as u32;
            // Give steel a brief bounce on nearby armour. Ordinary
            // physical particles and blood still cast no light.
            let contact = mode == Expand::Facing as u32 && mask == Mask::Contact as u32;
            let flame = mode == Expand::Upright as u32 && mask == Mask::Flames as u32;
            let [r, g, b] = if contact {
                [1., 0.56, 0.19]
            } else if r.max(g).max(b) > 0.0 {
                [r, g, b]
            } else if flame {
                [1.0, 0.13, 0.034]
            } else {
                continue;
            };
            let mut at = [v[0], v[1], v[2]];
            let (radius, gain) = if contact {
                (0.85, 1.75)
            } else if flame {
                at[1] += v[6] * 0.23;
                ((v[3].abs() * 2.2).clamp(0.35, 2.6), 0.55)
            } else if mask == Mask::Radiance as u32 {
                ((1.9 + 1.85 * v[3].abs()).min(3.6), 3.4)
            } else if mask == Mask::FireCore as u32 {
                // The incandescent head wins over its dimmer halo at the
                // same position. Keep it visible on sunlit cloth at arm's length.
                ((2.15 + 2.25 * v[3].abs()).min(3.65), 4.35)
            } else if mask == Mask::Disc as u32
                && (mode == Expand::Facing as u32 || mode == Expand::Exposed as u32)
            {
                // Suppress tiny orbiting motes without a hard brightness jump.
                let half = v[3].abs();
                let weight = ((half - 0.12) / 0.14).clamp(0., 1.);
                ((1.16 + 3.7 * half).min(2.8), weight * 1.23)
            } else if mode == Expand::Fixed as u32
                && (mask == Mask::Mark as u32
                    || mask == Mask::Ring as u32
                    || mask == Mask::FireWave as u32)
            {
                let Some(opposite) = vertices.get(i + 2) else {
                    continue;
                };
                // The shared corner also starts the second triangle,
                // whose far vertex is the side rather than the diagonal.
                if opposite[9..11] != [1.0, 1.0] {
                    continue;
                }
                let size = (v[0] - opposite[0]).abs() * 0.5;
                at = std::array::from_fn(|j| (at[j] + opposite[j]) * 0.5);
                if mask == Mask::FireWave as u32 {
                    // The hot layer grows with the pressure front. Give the
                    // whole blast one elevated emitter independent of casualties.
                    at[1] += (size * 0.24).clamp(0.2, 1.65);
                    ((size * 1.26).clamp(1.0, 10.0), 2.25)
                } else {
                    at[1] += 0.23;
                    ((0.85 + size).min(3.2), 0.72)
                }
            } else if mode == Expand::AboutAxis as u32
                && (mask == Mask::Beam as u32 || mask == Mask::Chain as u32)
            {
                let Some(tip) = vertices.get(i + 1) else {
                    continue;
                };
                // One emitter at the endpoint of a full beam. Short sparks
                // and ribbon segments don't compete with the main source.
                if tip[9..11] != [1.0, 0.0] || distance2(at, [tip[0], tip[1], tip[2]]) < 1.0 {
                    continue;
                }
                at = [tip[0], tip[1], tip[2]];
                (1.68, 0.88)
            } else {
                continue;
            };
            let power = v[15] * gain;
            let entry = [at[0], at[1], at[2], radius, r, g, b, power];
            if power <= 0.0 || !entry.iter().all(|v| v.is_finite()) {
                continue;
            }
            // Keep the strongest four distinct sources without allocation.
            // A mark, ring and centre flash at one point must not stack.
            let index = lights
                .0
                .iter()
                .position(|l| l[3] > 0.0 && distance2(at, [l[0], l[1], l[2]]) < 0.16)
                .or_else(|| lights.0.iter().position(|l| l[3] == 0.0))
                .unwrap_or_else(|| {
                    (0..4)
                        .min_by(|&a, &b| lights.0[a][7].total_cmp(&lights.0[b][7]))
                        .unwrap_or(0)
                });
            if power > lights.0[index][7] {
                lights.0[index] = entry;
            }
        }
        lights
    }
}

fn distance2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfx_shapes::{Paint, beam, exposed_billboard, ring};
    fn palette() -> Tints {
        let mut colours = [[0.0; 3]; MAX_FAMILIES];
        let mut family = Family {
            shader: Shader::Fire,
            core: [3.2, 1.4, 0.35],
            edge: [1., 0.18, 0.02],
            shade: 0.35,
        };
        colours[0] = tint(&family);
        family.shader = Shader::Physical;
        colours[1] = tint(&family);
        colours
    }
    fn paint(mask: Mask) -> Paint {
        Paint {
            family: 0,
            mask,
            life: 0.35,
            seed: 0.38,
            strength: 0.8,
        }
    }
    #[test]
    fn a_physical_strike_lights_only_the_contact_and_expires_with_it() {
        let mut v = Vec::new();
        let at = [0.3, 1.4, -0.7];
        let spark = Paint {
            family: 1,
            ..paint(Mask::Spark)
        };
        beam(&mut v, at, [1., 1.6, -0.4], 0.01, &spark);
        assert!(!Lights::collect(&v, &palette()).active());
        exposed_billboard(
            &mut v,
            at,
            at,
            0.26,
            &Paint {
                mask: Mask::Contact,
                ..spark
            },
        );
        let result = Lights::collect(&v, &palette());
        assert_eq!(result.0[0][..3], at);
        assert!(result.0[0][7] > 1.);
        assert_eq!(result.0[1], [0.; 8]);
        assert!(!Lights::collect(&[], &palette()).active());
    }

    #[test]
    fn one_source_at_the_centre_of_a_two_triangle_sigil() {
        let mut v = Vec::new();
        ring(&mut v, [1.0, 0.0, 2.0], 1.4, &paint(Mask::Mark));
        let lights = Lights::collect(&v, &palette());
        assert!(lights.active());
        assert_eq!(lights.0[0][1], 0.23);
        assert!((lights.0[0][0] - 1.0).abs() < 1e-5);
        assert_eq!(lights.0[1], [0.0; 8]);
        let mut bytes = [0_u8; 128];
        lights.pack(&mut bytes);
        assert_eq!(bytes[16..20], 1.0_f32.to_le_bytes());
        assert!(bytes[32..].iter().all(|&x| x == 0));
        Lights::collect(&[], &palette()).pack(&mut bytes);
        assert_eq!(bytes, [0; 128]);
    }
    #[test]
    fn rage_lights_the_bearer_without_turning_blood_drops_into_lamps() {
        use crate::status::{Bearer, Status, add_status};
        let bearer = Bearer {
            base: [1., 0., 2.],
            height_m: 2.4,
            radius_m: 0.68,
            standing: true,
        };
        let mut v = Vec::new();
        add_status(&mut v, Status::Bleeding, 1, &bearer, 0);
        assert!(!Lights::collect(&v, &palette()).active());
        let rage = Status::of_condition("raging").unwrap();
        add_status(&mut v, rage, 1, &bearer, 1);
        let lights = Lights::collect(&v, &palette());
        let [x, y, z, radius, red, green, blue, gain] = lights.0[0];
        assert_eq!([x, z], [1., 2.]);
        assert!((0.45..0.7).contains(&y));
        assert!((1.6..2.1).contains(&radius));
        assert!(red > green && green > blue && gain > 0.);
        assert_eq!(lights.0[1], [0.; 8]);
    }

    #[test]
    fn the_blast_lights_the_whole_footprint_and_expires_with_the_sheet() {
        let mut v = Vec::new();
        ring(&mut v, [3., 0., -2.], 7., &paint(Mask::FireWave));
        let lights = Lights::collect(&v, &palette());
        assert_eq!(lights.0[0][..3], [3., 1.65, -2.]);
        assert!(lights.0[0][3] > 7.);
        assert_eq!(lights.0[1], [0.; 8]);
        for vertex in &mut v {
            vertex[15] = 0.;
        }
        assert!(!Lights::collect(&v, &palette()).active());
    }

    #[test]
    fn only_the_live_magical_head_lights_the_surface() {
        let mut v = Vec::new();
        let p = paint(Mask::Disc);
        exposed_billboard(&mut v, [2., 1., 0.], [1., 1., 0.], 0.25, &p);
        let lights = Lights::collect(&v, &palette());
        assert_eq!(lights.0[0][..3], [2., 1., 0.]);
        assert!(lights.0[0][4] > lights.0[0][5]);
        for a in &mut v {
            a[11] = 1.;
        }
        assert!(!Lights::collect(&v, &palette()).active());
        beam(&mut v, [1., 1., 1.], [1., 1., 3.], 0.1, &paint(Mask::Beam));
        let lights = Lights::collect(&v, &palette());
        assert_eq!(lights.0[0][..3], [1., 1., 3.]);
        assert_eq!(lights.0[1], [0.; 8]);
    }
}
