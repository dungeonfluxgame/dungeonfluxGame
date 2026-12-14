//! A single moving composition for a group entering together. Each pair
//! carries the start and end of one approach, including its floor heights.
use super::*;

/// Frame the whole formation from a front quarter. Search once per wave.
/// The fixed lens and the fit over both endpoints keep even staggered walkers
/// in frame without a pan back and forth between individual arrivals.
pub fn reinforcements(
    routes: &[(Figure, Figure)],
    others: &[Figure],
    yaw_now: f32,
    aspect: f32,
    room: &Room,
) -> Option<(Pose, Pose)> {
    let take = Take::reinforcements();
    let view = (take.fov, aspect);
    let mut frame = room.frame.clone();
    frame.top = frame.top.max(0.15);
    frame.bottom = frame.bottom.min(0.86);
    let mut direction = [0_f32; 2];
    let mut points = Vec::with_capacity(4 * routes.len());
    for &(a, b) in routes {
        direction[0] += b.feet[0] - a.feet[0];
        direction[1] += b.feet[2] - a.feet[2];
        points.extend([a.feet, a.head(), b.feet, b.head()]);
    }
    let facing = if direction[0].hypot(direction[1]) > 0.1 {
        direction[0].atan2(direction[1])
    } else {
        yaw_now
    };
    let centre = framing(&points, 0.)?.centre;
    let compose = |yaw, pitch| {
        let at = |pitch| {
            let mut pose = Pose {
                target: centre,
                distance_m: 1.,
                yaw,
                pitch,
            };
            pose.distance_m = fit_points(&points, &pose, view, &frame).max(5.);
            placed(pose, view, &frame)
        };
        raised(at, at(pitch), (room.lowest_eye_m, HIGHEST_PITCH))
    };
    let first: Vec<_> = routes.iter().map(|r| r.0).collect();
    let last: Vec<_> = routes.iter().map(|r| r.1).collect();
    let mut best = None;
    for offset in [-0.34_f32, 0.34, -0.56, 0.56, -0.18, 0.18, -0.85, 0.85] {
        for pitch in [take.pitch, 0.70, HIGHEST_PITCH] {
            let yaw = facing + offset;
            let pose = compose(yaw, pitch);
            let mut start = compose(yaw + 0.085 * offset.signum(), pitch + 0.036);
            start.distance_m = start.distance_m.max(pose.distance_m) * 1.09;
            // Check clearance through the arc. A blocked end or a branch at
            // the edge can otherwise sweep over the cast during the push.
            let mut cost = (offset.abs() - 0.38).abs() * 3.
                + (pitch - take.pitch).abs() * 4.
                + wrapped(yaw - yaw_now).abs() * 0.18
                + pose.distance_m * 0.12;
            for t in [0., 0.5, 1.] {
                let p = Take::travel(start, pose, t);
                let eye = p.eye();
                if room.scenery.covers(eye) || eye[1] < room.lowest_eye_m {
                    cost += 1000.;
                }
                cost += room.scenery.edges(p, view) as f32 * 0.5;
                for cast in [&first, &last] {
                    cost += hidden_points(cast, &room.scenery, eye, &|_| false) as f32 * 50.;
                    cost += overlap_tenths(cast, &p, view) as f32 * 0.7;
                    for f in cast {
                        if screen_box(f, &p, view)
                            .is_none_or(|b| !frame.holds(&b) || frame.crowds(&b))
                        {
                            cost += 45.;
                        }
                        cost += hidden_share(f, others, &p, view) * 8.;
                    }
                }
            }
            if best.is_none_or(|(prior, _, _)| cost < prior) {
                best = Some((cost, start, pose));
            }
        }
    }
    best.map(|(_, start, pose)| (start, pose))
}
