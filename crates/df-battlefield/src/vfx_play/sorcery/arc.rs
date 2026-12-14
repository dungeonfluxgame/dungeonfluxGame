//! A stepped leader with branching return strokes. Every branch starts on a
//! real vertex. Progress along the channel is monotone even at sharp kinks.
use super::*;
type Point = [f32; 3];

pub(super) fn hash(n: u32) -> f32 {
    let mut z = n.wrapping_mul(0x9e3779b9);
    z = (z ^ (z >> 16)).wrapping_mul(0x85ebca6b);
    ((z ^ (z >> 13)) >> 8) as f32 / 16777216.
}

fn leader(a: Point, b: Point, seed: u32, count: usize) -> Vec<Point> {
    stepped(a, b, seed, count, [0., 1., 0.])
}

fn stepped(a: Point, b: Point, seed: u32, count: usize, sight: Point) -> Vec<Point> {
    let len = distance(a, b);
    let axis = unit(std::array::from_fn(|k| b[k] - a[k])).unwrap_or([1., 0., 0.]);
    let side = unit(cross(axis, sight))
        .or_else(|| unit(cross(axis, [0., 1., 0.])))
        .unwrap_or([1., 0., 0.]);
    let up = cross(side, axis);
    // Set the dominant changes of direction first. Subdividing a straight
    // spine with fine noise alone reads as a soft wire at gameplay distance.
    let segments = if count > 16 {
        (len * 1.16).round().clamp(6., 14.) as usize
    } else {
        3
    };
    let step = len / segments as f32;
    let mut points = Vec::with_capacity(segments + 1);
    points.push(a);
    // Keep the largest kinks across the line of sight. A turn toward
    // the camera can close into a loop once projected at a grazing angle.
    // A leader makes long runs, hard steps and occasional double kicks
    // to the same side. Normalise the run lengths to land exactly on b.
    let run = |i: usize| 0.28 + 1.86 * hash(seed + i as u32 * 19).powi(2);
    let total: f32 = (1..=segments).map(run).sum();
    let mut offset = 0.;
    let mut sign = if hash(seed + 211) > 0.5 { 1. } else { -1. };
    let mut previous = 0.;
    for i in 1..segments {
        let code = seed + i as u32 * 19;
        offset += run(i);
        let u = offset / total;
        let (sin, cos) = (0.38 * (hash(code + 3) - 0.5)).sin_cos();
        if hash(code + 13) < 0.68 {
            sign = -sign;
        }
        let d = (previous * 0.24 + sign * (0.19 + 0.58 * hash(code + 9))).clamp(-0.88, 0.88);
        previous = d;
        points.push(std::array::from_fn(|k| {
            a[k] + (b[k] - a[k]) * u + step * d * (side[k] * cos + up[k] * sin)
        }));
    }
    points.push(b);
    let mut magnitude = step * 0.231;
    let mut level = 1;
    // Budget the main strike separately from the fine forks so a zoomed
    // strike retains sharp small corners between the big direction changes.
    let detail = if count > 16 {
        count.next_power_of_two()
    } else {
        count
    };
    while points.len() <= detail {
        let mut next = Vec::with_capacity(points.len() * 2 - 1);
        for (i, edge) in points.windows(2).enumerate() {
            let key = seed.wrapping_add(level * 1024 + i as u32 * 7);
            let u = 0.30 + 0.40 * hash(key);
            let (sin, cos) = (TAU * hash(key.wrapping_add(1))).sin_cos();
            let d = magnitude * (0.32 + 0.94 * hash(key.wrapping_add(2)));
            next.push(edge[0]);
            next.push(std::array::from_fn(|k| {
                edge[0][k]
                    + (edge[1][k] - edge[0][k]) * u
                    + d * (side[k] * cos + 0.13 * up[k] * sin)
            }));
        }
        next.push(b);
        magnitude *= 0.54;
        points = next;
        level += 1;
    }
    if count > 16 {
        // Keep an unobstructed approach at both silhouettes. Constrain
        // lateral travel in metres, including the fine subdivisions.
        for pt in &mut points[1..] {
            let along = (0..3).map(|k| (pt[k] - a[k]) * axis[k]).sum::<f32>();
            let near = along.min(len - along).max(0.);
            let gain = smoothstep(0., 1.21_f32.min(0.24 * len), near);
            for k in 0..3 {
                let centre = a[k] + along * axis[k];
                pt[k] = centre + (pt[k] - centre) * gain;
            }
        }
        *points.last_mut().unwrap() = b;
    }
    points
}

// Discard sub-core wiggles on the way to the GPU. A cluster of luminous
// quads shorter than the core looks like a round bead at a sharp corner.
// Keep the largest break in each run, then refine both sides separately.
fn corners(points: &[Point], tolerance: f32) -> Vec<Point> {
    fn prune(points: &[Point], tol2: f32, result: &mut Vec<Point>) {
        let a = points[0];
        let b = points[points.len() - 1];
        let delta: Point = std::array::from_fn(|k| b[k] - a[k]);
        let dot = |a: Point, b: Point| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let scale = 1. / dot(delta, delta).max(1e-9);
        let mut largest = tol2;
        let mut split = 0;
        for (i, p) in points[1..points.len() - 1].iter().enumerate() {
            let v = std::array::from_fn(|k| p[k] - a[k]);
            let t = (dot(v, delta) * scale).clamp(0., 1.);
            let err = std::array::from_fn(|k| v[k] - delta[k] * t);
            let d2 = dot(err, err);
            if d2 > largest {
                split = i + 1;
                largest = d2;
            }
        }
        if split == 0 {
            result.push(b);
        } else {
            prune(&points[..=split], tol2, result);
            prune(&points[split..], tol2, result);
        }
    }
    let mut result = vec![points[0]];
    prune(points, tolerance * tolerance, &mut result);
    result
}

fn channel(out: &mut Vec<VfxVertex>, points: &[Point], width: f32, thin: bool, p: Paint) {
    for (i, e) in points.windows(2).enumerate() {
        let progress = i as f32 / (points.len() - 1) as f32;
        let taper = if thin {
            (1. - progress).powf(1.35).max(0.08)
        } else {
            // The return current briefly swells in the channel, tapering
            // toward the receiver. Keep both ends visible during decay.
            let front = (1. - progress - p.life * 1.78) * 5.;
            let current = 1.14 - progress * 0.54 + 0.59 * (-front * front).exp();
            // A fixed variation along this channel, so a repeated stroke
            // relights its narrow necks and wider pockets in the same places.
            current * (0.68 + 0.52 * hash((p.seed * 65535.) as u32 + i as u32 * 37))
        };
        // Drawing each edge separately keeps the bends pointed. Only a tiny
        // overlap at the vertex covers the join, with no second parallel path.
        let dir = unit(std::array::from_fn(|k| e[1][k] - e[0][k])).unwrap_or([0.; 3]);
        let pad = (width * 0.082).min(distance(e[0], e[1]) * 0.1);
        let from = std::array::from_fn(|k| e[0][k] - dir[k] * pad);
        let to = std::array::from_fn(|k| e[1][k] + dir[k] * pad);
        beam(
            out,
            from,
            to,
            width * taper,
            &tint(
                p,
                Mask::Discharge,
                if thin { 1. - progress * 0.75 } else { 1. },
            ),
        );
    }
}

pub(super) fn finger(
    out: &mut Vec<VfxVertex>,
    a: Point,
    b: Point,
    seed: u32,
    width: f32,
    p: Paint,
) {
    let path = leader(a, b, seed, 12);
    channel(out, &path, width, true, p);
}

pub(super) fn fork(out: &mut Vec<VfxVertex>, a: Point, b: Point, phase: f32, p: Paint) {
    discharge(out, a, b, phase, p, [a[0], a[1] + 1., a[2]]);
}

pub(super) fn discharge(
    out: &mut Vec<VfxVertex>,
    a: Point,
    b: Point,
    phase: f32,
    p: Paint,
    eye: Point,
) {
    let span = distance(a, b);
    if span < 0.015 {
        return;
    }
    let major = span > 1.45;
    let key = (p.seed * 65535.) as u32 + (phase * 0.32).floor().abs() as u32 * 97;
    let count = if major {
        (span * 8.5).round().clamp(20., 96.) as usize
    } else {
        8
    };
    let sight = std::array::from_fn(|k| eye[k] - a[k]);
    let raw = stepped(a, b, key, count, sight);
    let path = if major { corners(&raw, 0.034) } else { raw };
    let width = if major {
        0.098
    } else {
        (span * 0.074).min(0.046)
    };
    let intensity = 1.18 + 0.26 * (phase * 0.32 * TAU).cos();
    channel(
        out,
        &path,
        width,
        false,
        tint(p, Mask::Discharge, intensity),
    );
    if !major {
        return;
    }
    let dir = unit(std::array::from_fn(|k| b[k] - a[k])).unwrap_or([1., 0., 0.]);
    let side = unit(cross(dir, sight)).unwrap_or([1., 0., 0.]);
    let up = cross(side, dir);
    billboard(out, a, 0.44, &tint(p, Mask::Star, 0.59 * intensity));
    let mut used = [0; 6];
    for i in 0..(4 + (hash(key + 87) * 3.) as usize) {
        let k = key + i as u32 * 53;
        let Some(index) = (0..8)
            .map(|j| ((0.17 + 0.63 * hash(k + 123 + j)) * (path.len() - 1) as f32) as usize)
            .find(|idx| {
                used[..i]
                    .iter()
                    .all(|&other| idx.abs_diff(other) > path.len() / 16)
            })
        else {
            continue;
        };
        used[i] = index;
        let origin = path[index];
        let base: Point = std::array::from_fn(|j| origin[j] - a[j]);
        let sign = (base[0] * side[0] + base[1] * side[1] + base[2] * side[2]).signum();
        let angle = if sign < 0. { TAU * 0.5 } else { 0. } + (hash(k + 5) - 0.5) * 0.8;
        let length = (span * 0.19).min(2.15) * (0.41 + 0.79 * hash(k + 9));
        let rake = -0.38 + 1.62 * hash(k + 21);
        let length = length / (1. + rake * rake).sqrt();
        let end = std::array::from_fn(|j| {
            origin[j] + length * (dir[j] * rake + side[j] * angle.cos() + up[j] * angle.sin())
        });
        let branch = corners(&stepped(origin, end, k + 31, 16, sight), 0.021);
        channel(
            out,
            &branch,
            width * (0.74 + 0.19 * hash(k + 32)),
            true,
            tint(p, Mask::Discharge, 1.14),
        );
        if length > 0.83 {
            let start = branch[(branch.len() as f32 * (0.3 + 0.4 * hash(k + 11))) as usize];
            let tip = std::array::from_fn(|j| {
                start[j] + length * 0.36 * (dir[j] + up[j] * angle.cos() - side[j] * angle.sin())
            });
            channel(
                out,
                &leader(start, tip, k + 89, 4),
                width * 0.26,
                true,
                tint(p, Mask::Discharge, 0.65),
            );
        }
    }
    for i in [0, path.len() / 3, 2 * path.len() / 3] {
        billboard(
            out,
            path[i],
            0.69,
            &tint(p, Mask::Radiance, 0.66 * intensity),
        );
    }
}

#[test]
fn the_visible_channel_keeps_its_sharp_turns_after_filtering() {
    let (a, b) = ([0., 1., 0.], [10., 1., 0.]);
    for seed in 1..=64 {
        let path = corners(&leader(a, b, seed, 80), 0.034);
        assert_eq!(path.first(), Some(&a));
        assert_eq!(path.last(), Some(&b));
        let bends = path
            .windows(3)
            .filter(|w| {
                let v = |a: Point, b: Point| unit(std::array::from_fn(|i| b[i] - a[i])).unwrap();
                let u = v(w[0], w[1]);
                let r = v(w[1], w[2]);
                u[0] * r[0] + u[1] * r[1] + u[2] * r[2] < 0.55
            })
            .count();
        assert!(bends >= 4, "seed {seed}: {bends} sharp bends");
    }
}

#[test]
fn leader_mixes_short_and_long_runs_and_breaks_the_zigzag() {
    // A ten metre strike has twelve main runs, each subdivided in half
    // until we have enough detail. Measure the coarse turns separately.
    let mut double_steps = 0;
    let mut long_runs = 0;
    for seed in 1..=32 {
        let p = leader([0.; 3], [10., 0., 0.], seed, 80);
        let spine: Vec<_> = p.iter().step_by((p.len() - 1) / 12).collect();
        for pair in spine.windows(2) {
            if pair[0][2] * pair[1][2] > 0. {
                double_steps += 1;
            }
            if pair[1][0] - pair[0][0] > 1.45 {
                long_runs += 1;
            }
        }
    }
    assert!(double_steps > 45 && long_runs > 12);
}

#[test]
fn leader_is_deterministic_angular_and_never_doubles_back() {
    let a = [1., 1.23, 3.];
    let b = [10., 1.04, 5.];
    let path = leader(a, b, 503, 80);
    assert_eq!(path.first(), Some(&a));
    assert_eq!(path.last(), Some(&b));
    assert_eq!(path, leader(a, b, 503, 80));
    assert_ne!(path, leader(a, b, 504, 80));
    let dot = |a: Point, b: Point| (0..3).map(|k| a[k] * b[k]).sum::<f32>();
    let axis = std::array::from_fn(|k| b[k] - a[k]);
    let directions: Vec<Point> = path
        .windows(2)
        .map(|e| unit(std::array::from_fn(|k| e[1][k] - e[0][k])).unwrap())
        .collect();
    assert!(directions.iter().all(|&v| dot(v, axis) > 0.));
    assert!(
        directions
            .windows(2)
            .filter(|e| dot(e[0], e[1]) < 0.94)
            .count()
            > 60
    );
}
