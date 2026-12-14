//! The head sheds a continuous hot wake along the trajectory. Downstream
//! turbulence peels away cooler filaments, smoke and a handful of live cinders.
use super::arc::hash;
use super::*;

pub(super) fn fire(out: &mut Vec<VfxVertex>, pos: [f32; 3], r: f32, p: Paint) {
    let t = p.life;
    let lift = [pos[0], pos[1] + r * 0.16, pos[2]];
    billboard(out, pos, r * 1.34, &tint(p, Mask::Radiance, 0.46));
    for i in 0..3 {
        let a = i as f32 * 2.4 + t * 3.;
        let path: [[f32; 3]; 12] = std::array::from_fn(|j| {
            let u = 1. - j as f32 / 11.;
            let d = r * u * (0.63 + 0.25 * (a + u * 5.).cos());
            [
                pos[0] + (a + u * 3.).cos() * d,
                pos[1] + r * u * (1.23 + 0.47 * a.cos()),
                pos[2] + (a + u * 3.).sin() * d,
            ]
        });
        ribbon(
            out,
            &path,
            r * 0.47,
            &Paint {
                seed: p.seed + i as f32 * 0.17,
                ..tint(p, Mask::FireStream, 0.66)
            },
        );
    }
    billboard(out, lift, r * 0.68, &tint(p, Mask::Combustion, 0.83));
    billboard(out, pos, r * 0.52, &tint(p, Mask::FireCore, 0.91));
}

pub(in crate::vfx_play) fn fireball(
    out: &mut Vec<VfxVertex>,
    flight: &Flight,
    t: f32,
    open: f32,
    p: Paint,
) {
    let head = flight.at(t);
    let len = flight.length_m().max(0.01);
    // The thin end of the trail lingers past the cut to the wide lens.
    // Heavy smoke still dies out behind the projectile after 4.65 m.
    let reach = ((9.6 - 1.6 * t) / len).min(t);
    let radius = 0.19 + 0.14 * smoothstep(0., 0.17, t);
    let dir = flight.direction(t);
    let side = unit(cross(dir, [0., 1., 0.])).unwrap_or([1., 0., 0.]);
    let up = cross(side, dir);
    let spread = (t * len).min(1.);
    if reach > 0.001 {
        let wake = |w: f32, a: f32, extent: f32| {
            let centre = flight.at(t - w * reach);
            let d = w * spread * extent * (1. + 0.33 * (w * 17. + t * 9. + a).sin());
            std::array::from_fn(|k| {
                centre[k]
                    + d * (side[k] * a.sin() + up[k] * a.cos())
                    + if k == 1 { w * w * spread * 0.37 } else { 0. }
            })
        };
        // Keep the spine aligned with the trajectory. Wide strips on a
        // twisting, foreshortened path fold across themselves on release.
        let trace: [[f32; 3]; 16] =
            std::array::from_fn(|i| flight.at(t - reach * (1. - i as f32 / 15.)));
        let developed = smoothstep(0., 1.45, t * len);
        ribbon(
            out,
            &trace,
            radius * 1.32,
            &tint(p, Mask::FireStream, developed),
        );
        // Shed individual pockets of flame at fixed distances travelled.
        // As the head outruns them, buoyancy takes over and smoke disperses.
        let metres = t * len;
        let newest = (metres / 0.21).floor() as u32;
        for i in newest.saturating_sub(22)..=newest {
            let key = (p.seed * 65535.) as u32 + i * 29;
            let at = 0.21 * (i as f32 + hash(key) * 0.7);
            let age = (metres - at) / 4.65;
            if !(0.0..1.).contains(&age) {
                continue;
            }
            let mut pos = flight.at(at / len);
            let angle = TAU * hash(key + 3);
            let d = age * (0.13 + 0.42 * hash(key + 4));
            for k in 0..3 {
                pos[k] += d * (side[k] * angle.cos() + up[k] * angle.sin());
            }
            pos[1] += age * age * 0.54;
            let size = radius * (0.5 + 0.72 * hash(key + 1));
            let puff = Paint {
                seed: hash(key + 2),
                life: age,
                ..p
            };
            let fade = 1. - smoothstep(0.23, 1., age);
            if i % 2 == 0 {
                billboard(
                    out,
                    pos,
                    size * (1.21 + age),
                    &tint(puff, Mask::Soot, 0.46 * smoothstep(0.14, 0.58, age) * fade),
                );
            }
            billboard(
                out,
                pos,
                size,
                &tint(puff, Mask::Wisp, 0.39 * fade * smoothstep(0., 0.22, age)),
            );
        }
        for i in 0..18 {
            let w = (t * 1.6 + seed_of(19, i * 47)).fract();
            let a = i as f32 * 2.4 + t * 0.88;
            let extent = 0.28 + seed_of(34, i * 37) * 0.51;
            beam(
                out,
                wake((w + 0.016).min(1.), a, extent),
                wake(w, a, extent),
                0.023,
                &tint(p, Mask::Cinder, 1. - w * w),
            );
        }
    }
    billboard(out, head, radius * 2.15, &tint(p, Mask::Radiance, 0.88));
    billboard(out, head, radius, &tint(p, Mask::Combustion, 0.86));
    let ankle = [head[0], head[1] - 0.46, head[2]];
    billboard(out, ankle, 0.24, &tint(p, Mask::Radiance, 0.46));
    exposed_billboard(
        out,
        head,
        flight.at(open),
        radius * 1.08,
        &tint(p, Mask::FireCore, 1.07),
    );
}

/// A fast pressure front, then rising, cooling sheets of fire. Leave
/// gaps through the outer rim so the defending formation remains visible.
pub(in crate::vfx_play) fn fire_burst(
    out: &mut Vec<VfxVertex>,
    area: &StagedArea,
    feet: &[[f32; 3]],
    age_ms: f64,
    p: Paint,
) {
    let [x, y, z] = area.origin;
    let ground = y - area.view.origin_h_m + FLOOR_LIFT_M;
    let r = area.view.size_ft as f32 / FEET_PER_SQUARE * area.square_m;
    let t = p.life;
    // The shock travels on the contact clock, independently of how long
    // a particular recipe leaves smoke in the air.
    let travel = (age_ms / AREA_FLASH_AFTER_MS).clamp(0., 1.) as f32;
    let front = travel * (2. - travel);
    let radius = r * front;
    let pulse = 1. - smoothstep(0.17, 0.68, t);
    let flash = 1. - smoothstep(0.09, 0.39, t);
    ring(
        out,
        [x, ground, z],
        radius * 1.46,
        &tint(p, Mask::FireSpill, 0.18 * pulse),
    );
    // Keep the base of the explosion connected across open ground, then
    // let the cooler air eat through it before the smoke rises.
    if radius > 0.01 && pulse > 0. {
        ring(
            out,
            [x, ground + 0.18 * front, z],
            radius * 1.21,
            &tint(p, Mask::FireWave, pulse * (0.32 + 0.11 * flash)),
        );
    }
    // Real targets can stand above or below the centre or at a corner
    // of the rules footprint. Carry the flame up the slope to their feet.
    for (i, &[tx, ty, tz]) in feet.iter().enumerate() {
        let dx = tx - x;
        let dz = tz - z;
        let distance = dx.hypot(dz);
        let h = seed_of(113, i);
        let ignite = smoothstep(0.0, 0.27, front - 0.69 * (distance / r.max(0.1)).min(1.));
        let contact = [tx, ty + FLOOR_LIFT_M, tz];
        let hot = ignite * (1. - smoothstep(0.20, 0.52 + 0.21 * h, t));
        let paint = Paint { seed: h, ..p };
        ring(
            out,
            contact,
            area.square_m * (1.27 + h * 0.32),
            &tint(paint, Mask::FireSpill, 0.46 * hot),
        );
        if hot <= 0. {
            continue;
        }
        let lift = 0.3 + (1.05 + 0.61 * h) * smoothstep(0.0, 0.29, t);
        let centre = [tx, ty + lift * 0.49, tz];
        billboard(
            out,
            centre,
            0.51 + 0.30 * h,
            &tint(paint, Mask::Combustion, (0.19 + 0.43 * flash) * hot),
        );
        // The sheet curls out past the body, breaking into a plume rather
        // than drawing a uniform circle around an empty centre.
        let path: [[f32; 3]; 9] = std::array::from_fn(|j| {
            let u = 1. - j as f32 / 8.;
            let s = (0.21 + 0.86 * u) * front;
            let curl = (u * 5. + h * TAU + t * 10.).sin() * 0.24 * u;
            [
                x + dx * s + curl,
                ground + (ty + FLOOR_LIFT_M - ground) * s + 0.17 + lift * u * u,
                z + dz * s - curl,
            ]
        });
        if distance > 0.35 {
            ribbon(
                out,
                &path,
                0.66 + 0.21 * h,
                &tint(paint, Mask::FireStream, hot * 0.34),
            );
        }
        billboard(
            out,
            path[0],
            0.96 + 0.55 * h,
            &tint(paint, Mask::Soot, 0.39 * hot * (1. - flash)),
        );
    }
    // The hot centre folds upward into a cooler plume while the faster
    // tongues spread radially. Keep the low shell below eye height.
    for i in 0..7 {
        let h = seed_of(61, i);
        let a = p.seed + i as f32 * 2.4 + t * 0.5;
        let reach = radius * (0.1 + h * 0.28);
        let at = [
            x + reach * a.cos(),
            ground + 0.3 + t * (1.5 + h * 2.6),
            z + reach * a.sin(),
        ];
        let width = (0.35 + radius * (0.22 + 0.07 * h)).min(2.);
        let hot = 1. - smoothstep(0.16, 0.66 + 0.16 * h, t);
        billboard(
            out,
            at,
            width,
            &Paint {
                seed: h,
                ..tint(p, Mask::Combustion, 0.16 * hot)
            },
        );
        let ash = [at[0] + 0.6 * t, at[1] + 0.75 * t, at[2]];
        billboard(
            out,
            ash,
            width * 1.35,
            &tint(
                p,
                Mask::Soot,
                0.68 * smoothstep(0.09, 0.42, t) * (1. - smoothstep(0.65, 1., t)),
            ),
        );
    }
    ring(
        out,
        [x, ground, z],
        radius,
        &tint(p, Mask::Shockfront, 0.27 * flash),
    );
    let core = [x, y.max(ground) + 0.35 + 1.75 * t, z];
    billboard(
        out,
        core,
        (0.5 + radius * 0.32).min(2.5),
        &tint(p, Mask::Combustion, 0.28 * pulse),
    );
    billboard(out, core, r * 0.78, &tint(p, Mask::Radiance, 0.26 * pulse));
    for i in 0..24 {
        let h = seed_of(43, i);
        let a = i as f32 * 2.4 + p.seed;
        let life = ((t - 0.11 * h) / (0.68 + 0.21 * h)).clamp(0., 1.);
        if life <= 0. || life >= 1. {
            continue;
        }
        let dist = radius * (0.25 + 0.41 * h + 0.20 * life);
        let lift = (r * 0.42).min(2.8) * (0.48 + seed_of(7, i)) * (life * 3.2).min(1.);
        let hot = 1. - smoothstep(0.19, 0.86, life);
        let pt = |u: f32| {
            let radial = dist * (0.72 + 0.48 * u) + (0.84 - u) * u * 1.4;
            let theta = a + 0.13 * (u * 4. + life * 5.).sin();
            [
                x + radial * theta.cos() + 0.47 * life * u,
                ground + 0.18 + lift * u + 0.66 * life * life,
                z + radial * theta.sin(),
            ]
        };
        let path: [[f32; 3]; 8] = std::array::from_fn(|j| pt(1. - j as f32 / 7.));
        let width = (r * 0.118).min(0.76) * (0.7 + 0.62 * h);
        ribbon(
            out,
            &path,
            width,
            &Paint {
                seed: h,
                ..tint(p, Mask::FireStream, 0.51 * hot)
            },
        );
        billboard(
            out,
            pt(0.18),
            width * 1.64,
            &tint(p, Mask::Wisp, hot * 0.24),
        );
        billboard(
            out,
            pt(0.9),
            width * 1.9,
            &tint(
                p,
                Mask::Soot,
                0.44 * smoothstep(0.08, 0.43, life) * (1. - life),
            ),
        );
        beam(
            out,
            pt(1.04),
            pt(1.12),
            0.026,
            &tint(p, Mask::Cinder, 1. - life),
        );
    }
}

pub(in crate::vfx_play) fn detonate(out: &mut Vec<VfxVertex>, at: [f32; 3], miss: bool, p: Paint) {
    let t = p.life;
    let s = if miss { 0.76 } else { 1. };
    let p = Paint {
        strength: 1. - smoothstep(0.40, 1., t),
        ..p
    };
    let heat = 1. - smoothstep(0.058, 0.284, t);
    let growth = smoothstep(0., 0.28, t);
    if miss {
        ring(
            out,
            [at[0], at[1] + 0.045, at[2]],
            0.58 * s,
            &tint(p, Mask::Soot, growth),
        );
    }
    let smoke = [at[0] + 0.18 * t, at[1] + s * t * 0.69, at[2]];
    billboard(
        out,
        smoke,
        (0.36 + 0.48 * t) * s,
        &tint(p, Mask::Soot, 0.47 * growth),
    );
    billboard(
        out,
        at,
        s * 0.91,
        &tint(p, Mask::Radiance, 0.32 + 0.62 * heat),
    );
    billboard(
        out,
        at,
        s * (0.26 + 0.21 * growth),
        &tint(p, Mask::FireCore, heat),
    );
    let seed = (p.seed * 65535.) as u32;
    for i in 0..4 {
        // One plume keeps rising as the shorter sheets peel off. Avoid
        // seeds with four identical-height tongues or a flat blast.
        let sample = hash(seed + 137 + i * 89);
        let h = if i == 0 {
            0.74 + sample * 0.26
        } else {
            sample * 0.72
        };
        let a = TAU * hash(seed + i * 27);
        let height = s * (0.12 + growth * (0.18 + 0.58 * h));
        let path: [[f32; 3]; 10] = std::array::from_fn(|j| {
            let u = 1. - j as f32 / 9.;
            let d = s * (0.105 + 0.23 * growth) * u;
            [
                at[0] + d * (a + t * 2.1 + u).cos() + t * 0.14,
                at[1] + height * u - 0.18 * growth + 0.18 * t,
                at[2] + d * (a + t * 2.1 + u).sin(),
            ]
        });
        ribbon(
            out,
            &path,
            s * (0.067 + 0.074 * h),
            &Paint {
                seed: h,
                ..tint(p, Mask::FireStream, 0.64 * (1. - smoothstep(0.11, 0.48, t)))
            },
        );
    }
    billboard(
        out,
        at,
        s * (0.21 + 0.21 * growth),
        &tint(p, Mask::Combustion, heat),
    );
    for i in 0..41 {
        let key = seed + i * 59;
        let h = hash(key + 71);
        let a = TAU * hash(key + 35);
        let t = (t - hash(key + 3).powi(2) * 0.19) * (0.81 + 0.69 * hash(key + 11));
        if !(0.0..1.).contains(&t) {
            continue;
        }
        let pt = |u: f32| {
            let d = s * (0.18 + h * 0.98) * u * (2. - u);
            [
                at[0] + d * a.cos(),
                at[1] + u * s * (0.23 + 2.41 * hash(key + 5) - 1.84 * u),
                at[2] + d * a.sin(),
            ]
        };
        beam(
            out,
            pt((t - 0.031 - 0.045 * hash(key)).max(0.)),
            pt(t),
            0.012 + h * 0.018,
            &tint(p, Mask::Cinder, 1. - 0.53 * t),
        );
    }
}

#[test]
fn flight_has_one_core_continuous_trails_and_rising_impact() {
    let p = Paint {
        mask: Mask::Disc,
        life: 0.43,
        seed: 0.35,
        strength: 1.,
        family: 0,
    };
    let f = Flight {
        from: [1., 1., 1.],
        to: [11., 1.2, 3.],
        arc_m: 0.,
    };
    let mut out = Vec::new();
    fireball(&mut out, &f, p.life, 0.40, p);
    assert_eq!(
        out.iter()
            .filter(|v| v[12] == Mask::Combustion as u32 as f32)
            .count(),
        6
    );
    assert!(
        out.iter()
            .any(|v| v[12] == Mask::FireStream as u32 as f32 && v[..3] == f.at(p.life))
    );
    out.clear();
    detonate(&mut out, f.to, false, p);
    let height = out
        .iter()
        .filter(|v| v[12] == Mask::FireStream as u32 as f32)
        .map(|v| v[1])
        .fold(0., f32::max);
    assert!(height > f.to[1] + 0.55);
    // The hot centre has cooled away while the embers still travel.
    let active = |mask: Mask| {
        out.iter()
            .any(|v| v[12] == mask as u32 as f32 && v[15] > 0.)
    };
    assert!(!active(Mask::Combustion));
    assert!(active(Mask::Cinder));
}
