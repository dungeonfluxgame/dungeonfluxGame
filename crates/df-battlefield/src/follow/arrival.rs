//! The last tracking beat. Frame the route, the arrival and the closest
//! threats together. Do the angle search once when the shot is planned.
use super::*;

/// Complete the boom before even a six-step ripple can light up. Ease
/// both ends to rest and leave two 30 Hz frames for the tracking spring.
pub fn arrival_lift(remaining_ms: f64) -> f32 {
    let t = ((1100. - remaining_ms) / 900.).clamp(0., 1.) as f32;
    t * t * t * (t * (6. * t - 15.) + 10.)
}

/// Vertical field of view for the 16:9 TV coverage (~38 mm cinema lens).
pub const ARRIVAL_FOV: f32 = 0.52;

/// Continue the dolly toward the final square during the sweep. Start
/// further out so the move ends at the fitted distance, preserving the
/// first tile, the full pulse and the three closest opposing silhouettes.
pub fn arrive(mut fitted: Pose, destination: [f32; 3], remaining_ms: f64) -> Pose {
    let t = ((remaining_ms + 530.) / 1570.).clamp(0., 1.) as f32;
    let travel = t * t * (3. - 2. * t);
    fitted.distance_m *= 1. + 0.065 * travel;
    fitted.target = std::array::from_fn(|i| {
        fitted.target[i] + 0.055 * travel * (fitted.target[i] - destination[i])
    });
    fitted
}

pub struct Arrival<'a> {
    pub path: &'a [[f32; 3]],
    pub walker: Figure,
    pub square: f32,
    pub footprint: f32,
    pub nearby: &'a [Figure],
}

impl Arrival<'_> {
    pub fn compose(&self, track: Pose, view: (f32, f32), room: &Room) -> Pose {
        let Some(&last) = self.path.last() else {
            return track;
        };
        let steps = &self.path[self.path.len().saturating_sub(7)..];
        let dx = last[0] - steps[0][0];
        let dz = last[2] - steps[0][2];
        let length = dx.hypot(dz);
        let across = |yaw: f32| (dx * yaw.cos() - dz * yaw.sin()) / length.max(0.01);
        let side = across(track.yaw);
        let sweep = 0.59;
        let walker = Figure {
            feet: last,
            ..self.walker
        };
        let mut best = None;
        for i in -5..=5 {
            let turn = i as f32 * 0.2 * sweep;
            let yaw = track.yaw + turn;
            if side * across(yaw) < -0.01 {
                continue;
            }
            for pitch in [0.32_f32, 0.42, 0.52] {
                let pose = self.fit(
                    Pose {
                        target: last,
                        pitch: track.pitch.max(pitch),
                        yaw,
                        ..track
                    },
                    steps,
                    view,
                    &room.frame,
                );
                let eye = pose.eye();
                let blocked = |f: &Figure| room.scenery.blocks(eye, f.middle(), &|_| false);
                let cut = usize::from(eye[1] < room.lowest_eye_m || room.scenery.covers(eye));
                let obscured = 3 * usize::from(blocked(&walker))
                    + self.nearby.iter().filter(|f| blocked(f)).count();
                let mut crowd = 3. * hidden_share(&walker, self.nearby, &pose, view);
                let mut stacked = 0.;
                for f in self.nearby {
                    crowd += hidden_share(f, self.nearby, &pose, view)
                        + hidden_share(f, &[walker], &pose, view);
                    // Avoid looking straight down the row of opponents. On
                    // such a view the nearer figure and its label obscure both.
                    let x = f.feet[0] - last[0];
                    let z = f.feet[2] - last[2];
                    let facing = (x * yaw.sin() + z * yaw.cos()) / x.hypot(z).max(0.01);
                    stacked += facing.max(0.).powi(2);
                }
                let movement = if length < 0.1 { 0. } else { across(yaw).abs() };
                // Prefer a flank that separates silhouettes across the TV.
                let cost = cut as f32 * 1000.
                    + obscured as f32 * 30.
                    + crowd * 20.
                    + stacked * 1.15
                    + pose.distance_m * 0.54
                    + turn.abs() * 1.36
                    + (movement - 0.85).abs() * 2.5
                    + (pitch - 0.38).abs() * 5.
                    + room.scenery.edges(pose, view) as f32 * 0.25;
                if best.is_none_or(|(prior, _)| cost < prior) {
                    best = Some((cost, pose));
                }
            }
        }
        best.map_or(track, |(_, p)| p)
    }

    fn fit(
        &self,
        mut pose: Pose,
        steps: &[[f32; 3]],
        (fov, aspect): (f32, f32),
        frame: &Frame,
    ) -> Pose {
        let last = pose.target;
        let (right, up, forward) = pose.basis();
        let half = 0.5 * self.square * self.footprint;
        // Match grid.wgsl's full radius. The floor can slope under the
        // front, so leave an extra margin for the drape and its soft skirt.
        let radius = 0.38 * half + 2.24 * self.square;
        let tan = (fov * 0.5).tan();
        let lower = [
            tan * aspect * (2. * frame.left - 1.),
            tan * (1. - 2. * frame.bottom.min(0.92)),
        ];
        let upper = [
            tan * aspect * (2. * frame.right - 1.),
            tan * (1. - 2. * frame.top.max(0.145)),
        ];
        let mut distance = pose.distance_m.max(0.5);
        let mut lo = [f32::NEG_INFINITY; 2];
        let mut hi = [f32::INFINITY; 2];
        // Solve the two frustum planes on each axis for camera translation.
        // At distance d, lo - upper*d <= shift <= hi - lower*d. A disk's
        // extreme on a plane is its radius times the horizontal normal length.
        let mut include = |point: [f32; 3], radius: f32| {
            let v = std::array::from_fn(|i| point[i] - last[i]);
            let z = dot(v, forward);
            distance = distance.max(0.5 - z + radius * forward[0].hypot(forward[2]));
            for (k, axis) in [right, up].iter().enumerate() {
                let span =
                    |s: f32| radius * (axis[0] - s * forward[0]).hypot(axis[2] - s * forward[2]);
                let offset = dot(v, *axis);
                lo[k] = lo[k].max(offset - upper[k] * z + span(upper[k]));
                hi[k] = hi[k].min(offset - lower[k] * z - span(lower[k]));
            }
        };
        for &[x, y, z] in steps {
            for (u, v) in [(-half, -half), (half, -half), (-half, half), (half, half)] {
                include([x + u, y, z + v], 0.);
            }
        }
        include(
            [last[0], last[1] + self.walker.height_m + 0.25, last[2]],
            0.5 * half,
        );
        for f in self.nearby {
            let margin = (0.24 * f.height_m).clamp(0.35, 0.8);
            include(f.feet, margin);
            let mut head = f.head();
            head[1] += 0.38;
            include(head, margin);
        }
        for h in [-0.23, 0.23] {
            include([last[0], last[1] + h, last[2]], radius);
        }
        for k in 0..2 {
            distance = distance.max((lo[k] - hi[k]) / (upper[k] - lower[k]).max(0.02));
        }
        pose.distance_m = distance * 1.04;
        let slide = |k: usize| 0.5 * (lo[k] + hi[k] - (lower[k] + upper[k]) * pose.distance_m);
        pose.target = std::array::from_fn(|i| last[i] + right[i] * slide(0) + up[i] * slide(1));
        pose
    }
}
