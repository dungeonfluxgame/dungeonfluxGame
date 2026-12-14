//! Distant terrain for open-air battles. A direction-only function on the
//! environment cube avoids seams, screen-space swimming and per-frame work.
//! Angles are small enough to use the vertical ray component as elevation.

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn noise(x: f32, z: f32) -> f32 {
    let cell = |i: u32, j: u32| {
        let mut n = i.wrapping_mul(0x9e37_79b9) ^ j.wrapping_mul(0x85eb_ca6b);
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
        n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
        (n ^ (n >> 16)) as f32 * (2. / u32::MAX as f32) - 1.
    };
    let u = x.floor();
    let v = z.floor();
    let (a, b) = (smooth(x - u), smooth(z - v));
    let (u, v) = (u as i32 as u32, v as i32 as u32);
    let row = |j| cell(u, j) * (1. - a) + cell(u.wrapping_add(1), j) * a;
    row(v) * (1. - b) + row(v.wrapping_add(1)) * b
}

// The open-air cube also supplies the ground below the scanned rim. Project
// onto a horizontal plane so that the folds recede towards the skyline.
// Only the upper part of the valley needs detail. At steep angles an
// occasional seam in the scan should show quiet earth, never the HDR sky.
fn valley([x, y, z]: [f32; 3], ground: [f32; 3]) -> [f32; 3] {
    let scale = 1. / (-y).max(0.08);
    let (u, v) = (x * scale, z * scale);
    let shelf = noise(u * 0.85, v * 0.85);
    let ridge = noise(u * 2.8 + shelf * 0.8, v * 2.8);
    let scrub = noise(8.2 * u, 8.2 * v + ridge);
    let woodland = smooth(0.55 - 1.45 * shelf - 0.75 * ridge - 0.52 * scrub);
    let mist = smooth((y + 0.38) / 0.32);
    let detail = smooth((y + 0.74) / 0.37);
    let sun = 1.02 + 0.26 * ridge + 0.14 * scrub + 0.20 * shelf;
    std::array::from_fn(|i| {
        let meadow = [1.4, 1.55, 1.13][i];
        let trees = [0.42, 0.70, 0.56][i];
        let field = (meadow + (trees - meadow) * woodland) * ground[i] * sun;
        let air = [0.45, 0.52, 0.59][i];
        let valley = field + (air - field) * (mist * 0.38);
        ground[i] + (valley - ground[i]) * detail
    })
}

pub(crate) fn distant(ray: [f32; 3], sky: [f32; 3], ground: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = ray;
    if y >= 0.225 {
        return sky;
    }
    if y <= -0.15 {
        return valley(ray, ground);
    }
    let inv = 1. / x.hypot(z).max(0.01);
    let (x, z) = (x * inv, z * inv);
    let mut rgb = sky;
    // Each range has a different skyline and haze depth. Sample horizontal
    // directions in Cartesian space, continuous across all four face edges.
    let mist = [0.60, 0.64, 0.69];
    let stone = [ground[0] * 0.82, ground[1] * 1.14, ground[2] * 1.38];
    for (i, (height, relief, haze)) in [
        (0.096, 0.15, 0.78),
        (0.016, 0.09, 0.37),
        (-0.055, 0.053, 0.17),
    ]
    .into_iter()
    .enumerate()
    {
        let seed = 19.34 * i as f32;
        let (u, v) = (x * 4.35 + seed, z * 4.35 - 7.8);
        let peak = |a: f32, b: f32| {
            let mut ridge = 0.;
            let mut weight = 0.56;
            let mut f = 1.;
            for _ in 0..6 {
                ridge += weight * noise(a * f, b * f);
                weight *= 0.48;
                f *= 2.11;
            }
            ridge
        };
        let summit = height + relief * peak(u, v);
        let below = summit - y;
        if below < -0.008 {
            continue;
        }
        let slope = (peak(u - z * 0.055, v + x * 0.055) - peak(u + z * 0.055, v - x * 0.055)) * 2.6;
        let fold = noise(13. * u + 12. * y, 13. * v - 9. * y);
        let key = (0.46 + 0.38 * slope + 0.19 * fold + 0.26 * x - 0.15 * z).clamp(0., 1.);
        let veil = haze + 0.14 * smooth(below * 10.);
        let edge = smooth(0.5 + below / 0.014);
        for c in 0..3 {
            let lit = stone[c] * (0.68 + key * [0.98, 0.79, 0.54][c]);
            let colour = lit + (mist[c] - lit) * veil;
            rgb[c] += (colour - rgb[c]) * edge;
        }
    }
    if y < -0.08 {
        let field = valley(ray, ground);
        let blend = smooth((-y - 0.08) / 0.07);
        for c in 0..3 {
            rgb[c] += (field[c] - rgb[c]) * blend;
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn horizon_is_continuous_and_preserves_the_sky_and_deep_ground() {
        let sky = [1.7, 1.45, 1.12];
        let ground = [0.16, 0.13, 0.10];
        for i in 0..=360 {
            let t = (i as f32).to_radians();
            let at = |angle: f32, y: f32| distant([angle.sin(), y, angle.cos()], sky, ground);
            assert_eq!(at(t, 0.25), sky);
            assert_eq!(at(t, -0.91), ground);
            for y in [-0.58, -0.32, -0.15, -0.09, -0.02, 0., 0.05, 0.1, 0.17] {
                let p = at(t, y);
                let q = at(t + 0.00001, y);
                for c in 0..3 {
                    assert!((p[c] - q[c]).abs() < 0.01);
                    assert!(p[c].is_finite() && p[c] >= 0.);
                    if y <= -0.02 {
                        assert!(p[c] < 0.75);
                    }
                }
            }
        }
    }

    #[test]
    fn descending_views_keep_detail_without_a_sky_leak_or_a_seam() {
        let ground = [0.16, 0.13, 0.10];
        for y in [-0.15_f32, -0.24, -0.39, -0.57] {
            let mut low = 1_f32;
            let mut high = 0_f32;
            for i in 0..360 {
                let a = (i as f32).to_radians();
                let ray = |h: f32| {
                    let r = (1. - h * h).sqrt();
                    [r * a.sin(), h, r * a.cos()]
                };
                let colour = distant(ray(y), [40.; 3], ground);
                assert_eq!(colour, distant(ray(y), [0.; 3], ground));
                let next = distant(ray(y + 0.00001), [40.; 3], ground);
                for c in 0..3 {
                    assert!((next[c] - colour[c]).abs() < 0.003);
                }
                low = low.min(colour[1]);
                high = high.max(colour[1]);
            }
            assert!(high - low > 0.05);
        }
    }
}
