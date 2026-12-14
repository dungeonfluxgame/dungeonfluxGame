//! Close coverage for a single falling figure on the uncluttered TV frame.
use super::{Figure, Frame, Pose, Room, Take, dot, fit_points, placed};

/// Cut away from the exchange along the side of the falling body.
/// Check the moving frame and floor against the scan, and keep the head
/// and boots inside the matte through the end of the push.
pub fn fall_insert(
    actor: Figure,
    previous: Pose,
    head: [f32; 3],
    chest: [f32; 3],
    view: (f32, f32),
    room: &Room,
) -> Option<Pose> {
    let [x, y, z] = actor.feet;
    let h = actor.height_m;
    let axis = [head[0] - x, 0., head[2] - z];
    if !(0.16 * h..1.15 * h).contains(&axis[0].hypot(axis[2]))
        || view.1 < 4. / 3.
        || head[1] > y + h * 0.86
    {
        return None;
    }
    let eye = previous.eye();
    let incoming = (eye[0] - x).atan2(eye[2] - z);
    // Include both the current pose and where the shoulders can settle.
    // A circle sized for an unknown fall wastes much of the frame once
    // the head has tipped away from the grid centre. Fit a lengthwise
    // envelope with room for a bent leg and the outstretched forearm.
    let span = axis[0].hypot(axis[2]);
    let (dx, dz) = (axis[0] / span, axis[2] / span);
    let mut points = vec![head, chest];
    for i in 0..12 {
        let (sin, cos) = (std::f32::consts::TAU * i as f32 / 12.).sin_cos();
        for lift in [0., 0.21 * h] {
            points.push([
                x + h * (dx * 0.73 * cos - dz * 0.32 * sin),
                y + lift,
                z + h * (dz * 0.73 * cos + dx * 0.32 * sin),
            ]);
        }
    }
    points.push([head[0], head[1] + 0.09 * h, head[2]]);
    let frame = Frame {
        left: 0.085,
        right: 0.915,
        top: 0.155,
        bottom: 0.845,
        avoid: Vec::new(),
    };
    let take = Take::insert(false);
    let mut best = None;
    for offset in [-0.57, 0.57, -0.78, 0.78, -0.35, 0.35] {
        for pitch in [0.265, 0.365, 0.485] {
            let mut pose = Pose {
                target: [x, y + (chest[1] - y).clamp(0.13 * h, 0.27 * h), z],
                yaw: incoming + offset,
                pitch,
                distance_m: 1.,
            };
            let end = take.drift(pose, crate::beats::FALL_INSERT_MS);
            let distance = (fit_points(&points, &end, view, &frame) / end.distance_m)
                .max(fit_points(&points, &pose, view, &frame))
                .max(1.5 * h);
            pose.distance_m = distance;
            pose = placed(pose, view, &frame);
            let mut edge = 0;
            let mut clear = true;
            for t in [0., 0.5, 1.] {
                let shot = take.drift(pose, t * crate::beats::FALL_INSERT_MS);
                let eye = shot.eye();
                if eye[1] < room.lowest_eye_m
                    || room.scenery.covers(eye)
                    || [head, chest, pose.target]
                        .iter()
                        .any(|&p| room.scenery.blocks(eye, p, &|_| false))
                {
                    clear = false;
                    break;
                }
                edge = edge.max(room.scenery.edges(shot, view));
            }
            if clear {
                // Prefer the angle that separates head and feet. An angle
                // straight down the spine foreshortens the entire body.
                let along = dot(axis, pose.basis().2).abs() / h;
                let cost = distance / h + 2.4 * along + 0.35 * (offset.abs() - 0.57).abs();
                let score = (edge, (cost * 1000.) as u32);
                if best.is_none_or(|(old, _)| score < old) {
                    best = Some((score, pose));
                }
            }
        }
    }
    best.map(|(_, pose)| pose)
}

/// Keep the cause of a close knockdown in the picture, on the same
/// screen side as at impact. A distant or obscured attacker belongs
/// outside the insert. Test the full push, including the settling body.
#[cfg(any(target_arch = "wasm32", test))]
pub fn paired_fall(
    pair: [Figure; 2],
    previous: Pose,
    head: [f32; 3],
    chest: [f32; 3],
    view: (f32, f32),
    room: &Room,
) -> Option<Pose> {
    let [standing, falling] = pair;
    let [x, y, z] = falling.feet;
    let h = falling.height_m;
    let dx = x - standing.feet[0];
    let dz = z - standing.feet[2];
    let span = dx.hypot(dz);
    if view.1 < 4. / 3. || span < 0.45 * h || span > 1.85 * (standing.height_m + h) * 0.5 {
        return None;
    }
    let side = (dx * previous.yaw.cos() - dz * previous.yaw.sin()).signum();
    let broadside = dx.atan2(dz) - side * std::f32::consts::FRAC_PI_2;
    let frame = Frame {
        left: 0.055,
        right: 0.945,
        top: 0.109,
        bottom: 0.891,
        avoid: Vec::new(),
    };
    let mut points = vec![standing.head(), standing.feet, head, chest, falling.feet];
    let length = (head[0] - x).hypot(head[2] - z);
    let axis = if length > h * 0.15 {
        [(head[0] - x) / length, (head[2] - z) / length]
    } else {
        [dx / span, dz / span]
    };
    for end in [-0.56, 0.68] {
        for across in [-0.18, 0.18] {
            points.push([
                x + h * (axis[0] * end - axis[1] * across),
                y,
                z + h * (axis[1] * end + axis[0] * across),
            ]);
        }
    }
    let take = Take::insert(false);
    let mut best = None;
    // From beyond the defender's shoulder the attacker's face reads
    // above the receding body. Keep a profile option beside a wall.
    for turn in [0.48, 0.29, 0.63, 0.06, -0.22] {
        for pitch in [0.19, 0.31, 0.44] {
            let mid = standing.middle();
            let target = [
                mid[0] + dx * 0.56,
                (standing.head()[1] + y.min(mid[1])) * 0.5,
                mid[2] + dz * 0.56,
            ];
            let mut pose = Pose {
                target,
                yaw: broadside + side * turn,
                pitch,
                distance_m: 1.,
            };
            let mut fit = 0_f32;
            for ms in [0., 540., 1080.] {
                let shot = take.drift(pose, ms);
                fit = fit.max(fit_points(&points, &shot, view, &frame) / shot.distance_m);
            }
            pose.distance_m = fit;
            let mut cost =
                (turn - 0.48).abs() + 3. * (pitch - 0.19) + fit / (standing.height_m + h);
            let mut clear = true;
            for ms in [0., 540., 1080.] {
                let shot = take.drift(pose, ms);
                let eye = shot.eye();
                let path = [standing.head(), mid, head, chest];
                let head_x = shot.project(head, view.0, view.1)?[0];
                let actor_x = shot.project(mid, view.0, view.1)?[0];
                if (head_x - actor_x) * side < 0.21
                    || eye[1] < room.lowest_eye_m
                    || room.scenery.covers(eye)
                    || path
                        .iter()
                        .any(|&p| room.scenery.blocks(eye, p, &|_| false))
                {
                    clear = false;
                    break;
                }
                cost += room.scenery.edges(shot, view) as f32 * 0.55;
                cost += room.scenery.off_grid(shot, view) as f32 * 0.003;
            }
            if clear && best.is_none_or(|(score, _)| cost < score) {
                best = Some((cost, pose));
            }
        }
    }
    best.map(|(_, p)| p)
}
