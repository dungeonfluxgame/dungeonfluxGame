//! The dependency-free ragdoll backend: position-based dynamics on the body's 21 joint points.
//! Each fixed step runs substeps of: integrate, then project bone-length and torso-brace
//! distances, forward-only knee and inward-only elbow hinges (with their most folds), hip and
//! shoulder cones, spine, neck, wrist and ankle bends, and terrain contact with friction. Body
//! frames are rebuilt from the points with the pelvis's side as the legs' and spine's roll
//! reference and the chest's front as the arms'.
use df_rig::{Quat, Vec3};

use super::{
    RAGDOLL_BODY_COUNT, RAGDOLL_POINT_COUNT, RagdollBackend, RagdollBody, RagdollMode,
    RagdollPoint, RagdollSetup, RagdollSolver, Readback, ReflexAction, basis, blast_impulse,
};
use crate::error::AnimError;
use crate::terrain::{HeightFieldSurface, TerrainSurface};

use RagdollPoint as P;

const FIXED_STEP_S: f32 = 1.0 / 60.0;
const SUBSTEPS: usize = 10;
const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);
const KNEE_MOST_RAD: f32 = 145.0 * std::f32::consts::PI / 180.0;
const ELBOW_MOST_RAD: f32 = 150.0 * std::f32::consts::PI / 180.0;
/// Below this speed (metres a second) for [`SETTLE_STEPS`] fixed steps a body is settled.
const SETTLE_SPEED: f32 = 0.06;
const SETTLE_STEPS: u32 = 20;
const FRICTION_SHARE: f32 = 0.85;

/// The point masses in kilograms (a 73 kg figure).
fn point_mass_kg(point: RagdollPoint) -> f32 {
    match point {
        P::Hips => 10.0,
        P::Spine => 8.0,
        P::Chest => 12.0,
        P::Neck | P::HeadTop => 3.0,
        P::LeftShoulder | P::RightShoulder => 2.0,
        P::LeftElbow | P::RightElbow => 1.5,
        P::LeftWrist | P::RightWrist => 0.8,
        P::LeftFingertip | P::RightFingertip => 0.3,
        P::LeftHip | P::RightHip => 6.0,
        P::LeftKnee | P::RightKnee => 4.0,
        P::LeftAnkle | P::RightAnkle => 2.0,
        P::LeftToe | P::RightToe => 0.6,
    }
}

/// Constraint passes per substep.
const CONSTRAINT_PASSES: usize = 3;
/// A knee bent past this (radians) defines its own fold axis.
const CLEAR_BEND_RAD: f32 = 0.17;
/// How closely (cosine) a leg's bend must match its knee's axis to re-seat it.
const AXIS_ALIGNED_COS: f32 = 0.7;
/// How far toward its forward place a wrongly bent joint moves each pass.
const UNBEND_SHARE: f32 = 0.5;
/// The fastest a point may move, in metres a second.
const MOST_SPEED: f32 = 14.0;

/// The point's contact radius at a 0.95 m hip height, in metres.
fn point_radius_m(point: RagdollPoint) -> f32 {
    match point {
        P::Hips | P::Chest => 0.12,
        P::Spine => 0.11,
        P::Neck => 0.06,
        P::HeadTop => 0.09,
        P::LeftShoulder | P::RightShoulder => 0.06,
        P::LeftElbow | P::RightElbow => 0.05,
        // Hip to knee to ankle taper in a straight line, so a straight leg lying on the
        // ground stays straight instead of being bent backwards by the ground pass.
        P::LeftKnee | P::RightKnee => 0.057,
        P::LeftWrist | P::RightWrist | P::LeftAnkle | P::RightAnkle => 0.045,
        P::LeftFingertip | P::RightFingertip | P::LeftToe | P::RightToe => 0.03,
        P::LeftHip | P::RightHip => 0.07,
    }
}

/// Point pairs held rigid: every pair of the pelvis's and of the chest's points.
const BRACES: [(RagdollPoint, RagdollPoint); 12] = [
    (P::Hips, P::LeftHip),
    (P::Hips, P::RightHip),
    (P::LeftHip, P::RightHip),
    (P::Spine, P::LeftHip),
    (P::Spine, P::RightHip),
    (P::Hips, P::Spine),
    (P::Chest, P::LeftShoulder),
    (P::Chest, P::RightShoulder),
    (P::LeftShoulder, P::RightShoulder),
    (P::Neck, P::LeftShoulder),
    (P::Neck, P::RightShoulder),
    (P::Chest, P::Neck),
];

/// A distance kept between two points, as a share range of its starting length.
#[derive(Debug, Clone, Copy)]
struct Link {
    a: usize,
    b: usize,
    rest_m: f32,
    least_share: f32,
    most_share: f32,
}

/// The XPBD ragdoll (see the module).
#[derive(Debug, Clone)]
pub struct XpbdRagdoll {
    mode: RagdollMode,
    positions: [Vec3; RAGDOLL_POINT_COUNT],
    velocities: [Vec3; RAGDOLL_POINT_COUNT],
    inverse_masses: [f32; RAGDOLL_POINT_COUNT],
    radii: [f32; RAGDOLL_POINT_COUNT],
    links: Vec<Link>,
    /// Points the stagger mode holds still (hips and legs), with their held places.
    pinned: Vec<(usize, Vec3)>,
    /// Upper-body points pulled back toward their starting places in stagger mode.
    anchors: Vec<(usize, Vec3)>,
    frames: [Quat; RAGDOLL_BODY_COUNT],
    /// Each knee's fold axis (left, right): the leg's own bend when it is clear, else
    /// carried with the thigh.
    knee_axes: [Vec3; 2],
    terrain: HeightFieldSurface,
    scale: f32,
    pending_s: f32,
    calm_steps: u32,
    readback: Readback,
}

fn link(points: &[Vec3; RAGDOLL_POINT_COUNT], a: RagdollPoint, b: RagdollPoint) -> Link {
    Link {
        a: a.index(),
        b: b.index(),
        rest_m: (points[a.index()] - points[b.index()]).length(),
        least_share: 1.0,
        most_share: 1.0,
    }
}

fn bend(
    points: &[Vec3; RAGDOLL_POINT_COUNT],
    a: RagdollPoint,
    b: RagdollPoint,
    least_share: f32,
) -> Link {
    Link {
        least_share,
        ..link(points, a, b)
    }
}

impl XpbdRagdoll {
    pub fn new(setup: &RagdollSetup<'_>) -> Result<Self, AnimError> {
        let pose = setup.pose;
        let mut positions = *pose.points();
        let scale = pose.scale() * pose.hip_height_m().max(1e-3) / 0.95;
        let terrain = setup.terrain_patch()?;
        let radii = RagdollPoint::ALL.map(|point| point_radius_m(point) * scale);
        // Lift the body clear of the ground it starts in.
        let sink = RagdollPoint::ALL
            .iter()
            .map(|point| {
                let at = positions[point.index()];
                terrain.sample(at.x, at.z).height_y_m + radii[point.index()] - at.y
            })
            .fold(0.0_f32, f32::max);
        for position in &mut positions {
            position.y += sink;
        }
        let mut links: Vec<Link> = RagdollBody::ALL
            .iter()
            .map(|body| {
                let (a, b) = body.endpoints();
                link(&positions, a, b)
            })
            .collect();
        links.extend(BRACES.iter().map(|(a, b)| link(&positions, *a, *b)));
        links.extend([
            bend(&positions, P::Hips, P::Chest, 0.85),
            bend(&positions, P::Spine, P::Neck, 0.85),
            bend(&positions, P::Chest, P::HeadTop, 0.8),
            bend(&positions, P::LeftKnee, P::LeftToe, 0.7),
            bend(&positions, P::RightKnee, P::RightToe, 0.7),
        ]);
        let pinned = match setup.mode {
            RagdollMode::ActiveStagger { .. } => [
                P::Hips,
                P::Spine,
                P::LeftHip,
                P::RightHip,
                P::LeftKnee,
                P::RightKnee,
                P::LeftAnkle,
                P::RightAnkle,
                P::LeftToe,
                P::RightToe,
            ]
            .iter()
            .map(|point| (point.index(), positions[point.index()]))
            .collect(),
            RagdollMode::Collapse | RagdollMode::Knockback => Vec::new(),
        };
        let anchors = match setup.mode {
            RagdollMode::ActiveStagger { .. } => RagdollPoint::ALL
                .iter()
                .filter(|point| !pinned.iter().any(|(index, _)| *index == point.index()))
                .map(|point| (point.index(), positions[point.index()]))
                .collect(),
            RagdollMode::Collapse | RagdollMode::Knockback => Vec::new(),
        };
        let mut velocities = setup.point_velocities();
        if setup.mode == RagdollMode::Collapse {
            // The knees give way forward and the hips sag, so the body crumples rather than
            // toppling stiffly.
            for (point, push) in [
                (P::LeftKnee, 0.6),
                (P::RightKnee, 0.6),
                (P::Hips, -0.3),
                (P::Spine, -0.2),
            ] {
                let front = setup
                    .pose
                    .body_frame(RagdollBody::Hips)
                    .rotate(Vec3::new(0.0, 0.0, 1.0));
                velocities[point.index()] = velocities[point.index()] + front * push;
            }
        }
        Ok(Self {
            mode: setup.mode,
            positions,
            velocities,
            inverse_masses: RagdollPoint::ALL.map(|point| 1.0 / point_mass_kg(point)),
            radii,
            links,
            pinned,
            anchors,
            frames: *pose.frames(),
            knee_axes: [RagdollBody::LeftUpperLeg, RagdollBody::RightUpperLeg]
                .map(|body| pose.body_frame(body).rotate(Vec3::new(1.0, 0.0, 0.0))),
            terrain,
            scale,
            pending_s: 0.0,
            calm_steps: 0,
            readback: Readback::new(pose),
        })
    }

    fn at(&self, point: RagdollPoint) -> Vec3 {
        self.positions[point.index()]
    }

    fn fixed_step(&mut self) {
        let h = FIXED_STEP_S / SUBSTEPS as f32;
        let damping = match self.mode {
            RagdollMode::Collapse => 0.6,
            RagdollMode::Knockback => 0.25,
            RagdollMode::ActiveStagger { .. } => 2.0,
        };
        for _ in 0..SUBSTEPS {
            let before = self.positions;
            for index in 0..RAGDOLL_POINT_COUNT {
                self.velocities[index] = self.velocities[index] + GRAVITY * h;
                self.positions[index] = self.positions[index] + self.velocities[index] * h;
            }
            self.solve_stagger(h);
            // Gauss-Seidel passes, the ground last, so joint limits and contact agree.
            for _ in 0..CONSTRAINT_PASSES {
                self.solve_links();
                self.solve_hinges();
                self.solve_cones();
                self.solve_ground(&before);
            }
            for (index, was) in before.iter().enumerate() {
                let velocity = (self.positions[index] - *was) * (1.0 / h);
                // Contacts and limits that fight can pump energy in; no point outruns a fall.
                let speed = velocity.length();
                let velocity = if speed > MOST_SPEED {
                    velocity * (MOST_SPEED / speed)
                } else {
                    velocity
                };
                self.velocities[index] = velocity * (1.0 - (damping * h).min(0.5));
            }
        }
        self.rebuild_frames();
        let speeds = self.velocities.map(|velocity| velocity.length());
        let fastest = speeds.iter().copied().fold(0.0, f32::max);
        let mean = speeds.iter().sum::<f32>() / RAGDOLL_POINT_COUNT as f32;
        // At rest on average, with no point more than twitching (a propped hand may).
        let limit = SETTLE_SPEED * self.scale.max(0.2);
        self.calm_steps = if mean < limit && fastest < 4.0 * limit {
            self.calm_steps.saturating_add(1)
        } else {
            0
        };
    }

    fn move_pair(&mut self, a: usize, b: usize, correction: Vec3) {
        let (wa, wb) = (self.inverse_masses[a], self.inverse_masses[b]);
        let total = wa + wb;
        if total <= 0.0 {
            return;
        }
        self.positions[a] = self.positions[a] + correction * (wa / total);
        self.positions[b] = self.positions[b] - correction * (wb / total);
    }

    fn solve_links(&mut self) {
        for index in 0..self.links.len() {
            let Link {
                a,
                b,
                rest_m,
                least_share,
                most_share,
            } = self.links[index];
            let offset = self.positions[b] - self.positions[a];
            let length = offset.length();
            let Some(direction) = offset.normalized() else {
                continue;
            };
            let target = length.clamp(rest_m * least_share, rest_m * most_share);
            if (length - target).abs() > 1e-7 {
                self.move_pair(a, b, direction * (length - target));
            }
        }
    }

    /// Keeps a hinge's child segment folding about `axis` between straight and `most_rad`,
    /// moving the child's far point (and the point beyond it).
    #[allow(clippy::too_many_arguments, reason = "a hinge's inputs")]
    fn hinge(
        &mut self,
        root: RagdollPoint,
        middle: RagdollPoint,
        end: RagdollPoint,
        follower: RagdollPoint,
        axis: Vec3,
        most_rad: f32,
        plane_share: f32,
    ) {
        let upper = self.at(middle) - self.at(root);
        let lower = self.at(end) - self.at(middle);
        let (Some(upper_dir), Some(lower_dir)) = (upper.normalized(), lower.normalized()) else {
            return;
        };
        let Some(axis) = (axis - upper_dir * axis.dot(upper_dir)).normalized() else {
            return;
        };
        let fold = upper_dir
            .cross(lower_dir)
            .dot(axis)
            .atan2(upper_dir.dot(lower_dir));
        let knee = matches!(middle, P::LeftKnee | P::RightKnee);
        if knee && fold < 0.0 && fold > 0.5 * (most_rad - std::f32::consts::TAU) {
            // A knee bent the wrong way: move the knee itself to the front of the hip-to-ankle
            // line. The ankle often rests on the ground, whose friction would undo moving it.
            self.unbend(root, middle, end, axis, upper.length(), lower.length());
            return;
        }
        let off_plane = lower_dir.dot(axis);
        // Past its most fold the angle wraps negative: clamp to the nearer limit, never
        // snapping a folded limb straight.
        let clamped = if fold < 0.5 * (most_rad - std::f32::consts::TAU) {
            most_rad
        } else {
            fold.clamp(0.0, most_rad)
        };
        let share = if (clamped - fold).abs() > 1e-5 {
            1.0
        } else {
            plane_share * off_plane.abs().min(1.0)
        };
        if share <= 0.0 {
            return;
        }
        let wanted = Quat::from_axis_angle(axis, clamped).rotate(upper_dir);
        let direction = lower_dir.lerp(wanted, share).normalized().unwrap_or(wanted);
        let new_end = self.at(middle) + direction * lower.length();
        let shift = new_end - self.at(end);
        self.positions[end.index()] = new_end;
        self.positions[follower.index()] = self.positions[follower.index()] + shift;
    }

    /// Moves `middle` toward where segments of `upper_m` and `lower_m` from `root` and `end`
    /// meet folded forward about `axis`.
    fn unbend(
        &mut self,
        root: RagdollPoint,
        middle: RagdollPoint,
        end: RagdollPoint,
        axis: Vec3,
        upper_m: f32,
        lower_m: f32,
    ) {
        let line = self.at(end) - self.at(root);
        let (Some(line_dir), Some(forward)) = (
            line.normalized(),
            line.normalized()
                .and_then(|dir| dir.cross(axis).normalized()),
        ) else {
            return;
        };
        let distance = line.length().clamp(1e-4, upper_m + lower_m);
        let along =
            (distance * distance + upper_m * upper_m - lower_m * lower_m) / (2.0 * distance);
        let out = (upper_m * upper_m - along * along).max(0.0).sqrt();
        let shift = self.at(root) + line_dir * along + forward * out - self.at(middle);
        // The bending gradient: the joint moves forward, the root and end back, weighted by
        // their inverse masses so the correction keeps the body's momentum.
        let (w_root, w_middle, w_end) = (
            self.inverse_masses[root.index()],
            self.inverse_masses[middle.index()],
            self.inverse_masses[end.index()],
        );
        let share = UNBEND_SHARE / (w_middle + 0.25 * (w_root + w_end)).max(1e-6);
        self.positions[middle.index()] = self.at(middle) + shift * (w_middle * share);
        self.positions[root.index()] = self.at(root) - shift * (0.5 * w_root * share);
        self.positions[end.index()] = self.at(end) - shift * (0.5 * w_end * share);
    }

    fn pelvis_side(&self) -> Vec3 {
        (self.at(P::LeftHip) - self.at(P::RightHip))
            .normalized()
            .unwrap_or(Vec3::new(1.0, 0.0, 0.0))
    }

    fn chest_front(&self) -> Vec3 {
        let side = self.at(P::LeftShoulder) - self.at(P::RightShoulder);
        let up = self.at(P::Neck) - self.at(P::Chest);
        side.cross(up)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
    }

    fn pelvis_front(&self) -> Vec3 {
        let up = self.at(P::Spine) - self.at(P::Hips);
        self.pelvis_side()
            .cross(up)
            .normalized()
            .unwrap_or(Vec3::new(0.0, 0.0, 1.0))
    }

    fn solve_hinges(&mut self) {
        let [left_axis, right_axis] = self.knee_axes;
        self.hinge(
            P::LeftHip,
            P::LeftKnee,
            P::LeftAnkle,
            P::LeftToe,
            left_axis,
            KNEE_MOST_RAD,
            0.3,
        );
        self.hinge(
            P::RightHip,
            P::RightKnee,
            P::RightAnkle,
            P::RightToe,
            right_axis,
            KNEE_MOST_RAD,
            0.3,
        );
        let front = self.chest_front();
        for (shoulder, elbow, wrist, finger) in [
            (
                P::LeftShoulder,
                P::LeftElbow,
                P::LeftWrist,
                P::LeftFingertip,
            ),
            (
                P::RightShoulder,
                P::RightElbow,
                P::RightWrist,
                P::RightFingertip,
            ),
        ] {
            let upper = self.at(elbow) - self.at(shoulder);
            let Some(upper_dir) = upper.normalized() else {
                continue;
            };
            let square = front - upper_dir * front.dot(upper_dir);
            let Some(square) = square.normalized() else {
                continue;
            };
            self.hinge(
                shoulder,
                elbow,
                wrist,
                finger,
                upper_dir.cross(square),
                ELBOW_MOST_RAD,
                0.2,
            );
        }
    }

    /// Keeps segment `from -> to` within `most_rad` of `axis`, turning `to` (and `follower`).
    fn cone(
        &mut self,
        from: RagdollPoint,
        to: RagdollPoint,
        followers: &[RagdollPoint],
        axis: Vec3,
        most_rad: f32,
    ) {
        let segment = self.at(to) - self.at(from);
        let (Some(direction), Some(axis)) = (segment.normalized(), axis.normalized()) else {
            return;
        };
        let angle = direction.dot(axis).clamp(-1.0, 1.0).acos();
        if angle <= most_rad {
            return;
        }
        let turn_axis = direction.cross(axis).normalized().unwrap_or(Vec3::UP);
        let turn = Quat::from_axis_angle(turn_axis, angle - most_rad);
        let pivot = self.at(from);
        for point in std::iter::once(&to).chain(followers) {
            let offset = self.positions[point.index()] - pivot;
            self.positions[point.index()] = pivot + turn.rotate(offset);
        }
    }

    fn solve_cones(&mut self) {
        let (side, front) = (self.pelvis_side(), self.pelvis_front());
        let up = front.cross(side);
        let hip_axis = up * -1.0 + front * 0.35;
        let degrees = |value: f32| value.to_radians();
        self.cone(
            P::LeftHip,
            P::LeftKnee,
            &[P::LeftAnkle, P::LeftToe],
            hip_axis,
            degrees(95.0),
        );
        self.cone(
            P::RightHip,
            P::RightKnee,
            &[P::RightAnkle, P::RightToe],
            hip_axis,
            degrees(95.0),
        );
        let chest_side = (self.at(P::LeftShoulder) - self.at(P::RightShoulder))
            .normalized()
            .unwrap_or(side);
        self.cone(
            P::LeftShoulder,
            P::LeftElbow,
            &[P::LeftWrist, P::LeftFingertip],
            chest_side,
            degrees(115.0),
        );
        self.cone(
            P::RightShoulder,
            P::RightElbow,
            &[P::RightWrist, P::RightFingertip],
            chest_side * -1.0,
            degrees(115.0),
        );
        let spine_axis = self.at(P::Spine) - self.at(P::Hips);
        self.cone(P::Spine, P::Chest, &[], spine_axis, degrees(35.0));
        let chest_axis = self.at(P::Chest) - self.at(P::Spine);
        self.cone(P::Chest, P::Neck, &[], chest_axis, degrees(35.0));
        let neck_axis = self.at(P::Neck) - self.at(P::Chest);
        self.cone(P::Neck, P::HeadTop, &[], neck_axis, degrees(50.0));
        for (elbow, wrist, finger) in [
            (P::LeftElbow, P::LeftWrist, P::LeftFingertip),
            (P::RightElbow, P::RightWrist, P::RightFingertip),
        ] {
            let forearm = self.at(wrist) - self.at(elbow);
            self.cone(wrist, finger, &[], forearm, degrees(70.0));
        }
    }

    fn solve_stagger(&mut self, h: f32) {
        let RagdollMode::ActiveStagger { motor_stiffness } = self.mode else {
            return;
        };
        for (index, place) in &self.pinned {
            self.positions[*index] = *place;
        }
        let pull = (motor_stiffness.max(0.0) * h * h).min(1.0);
        for (index, place) in &self.anchors {
            let at = self.positions[*index];
            self.positions[*index] = at + (*place - at) * pull;
        }
    }

    fn solve_ground(&mut self, before: &[Vec3; RAGDOLL_POINT_COUNT]) {
        for (index, was) in before.iter().enumerate() {
            let at = self.positions[index];
            let hit = self.terrain.sample(at.x, at.z);
            let floor = hit.height_y_m + self.radii[index];
            if at.y >= floor {
                continue;
            }
            let was = *was;
            let below_step = self.terrain.sample(was.x, was.z).height_y_m;
            // Walking into a riser: push back out horizontally instead of up the step face.
            let corrected = if hit.height_y_m - below_step > 0.5 * self.radii[index]
                && was.y < hit.height_y_m
            {
                Vec3::new(was.x, at.y.max(below_step + self.radii[index]), was.z)
            } else {
                Vec3::new(at.x, floor, at.z)
            };
            let slide = Vec3::new(corrected.x - was.x, 0.0, corrected.z - was.z);
            self.positions[index] = corrected - slide * FRICTION_SHARE;
        }
        for body in RagdollBody::ALL {
            let (a, b) = body.endpoints();
            let middle = (self.at(a) + self.at(b)) * 0.5;
            // The segment tapers between its end points' radii, so its middle's is their mean.
            let floor = self.terrain.sample(middle.x, middle.z).height_y_m
                + (self.radii[a.index()] + self.radii[b.index()]) * 0.5;
            let sink = floor - middle.y;
            if sink > 0.0 {
                self.positions[a.index()].y += sink;
                self.positions[b.index()].y += sink;
            }
        }
    }

    /// Updates knee `side`'s fold axis from its leg and returns its thigh's frame: the thigh
    /// along `along`, its standard +X on the knee's axis.
    fn thigh_frame(&mut self, body: RagdollBody, side: usize, along: Vec3) -> Quat {
        let (hip, knee, ankle) = if side == 0 {
            (P::LeftHip, P::LeftKnee, P::LeftAnkle)
        } else {
            (P::RightHip, P::RightKnee, P::RightAnkle)
        };
        let upper = self.at(knee) - self.at(hip);
        let lower = self.at(ankle) - self.at(knee);
        let bend = upper.cross(lower);
        let carried = self.knee_axes[side];
        let clear = bend.length() > CLEAR_BEND_RAD.sin() * upper.length() * lower.length();
        // Only a bend close to the carried axis re-seats it: a sideways buckle must not flip it.
        let aligned = bend.dot(carried) > AXIS_ALIGNED_COS * bend.length();
        if let (true, Some(bend_axis)) = (clear && aligned, bend.normalized()) {
            self.knee_axes[side] = bend_axis;
        }
        let bone = body.bone();
        let old = self.frames[body.index()];
        let swung = (Quat::from_to(old.rotate(bone.rest_direction()), along) * old).normalized();
        let frame = basis(bone.rest_direction(), Vec3::new(1.0, 0.0, 0.0))
            .zip(basis(along, self.knee_axes[side]))
            .map_or(swung, |(standard, world)| {
                (world * standard.inverse()).normalized()
            });
        // Keep the axis square to the thigh, as the frame carries it.
        self.knee_axes[side] = frame.rotate(Vec3::new(1.0, 0.0, 0.0));
        frame
    }

    fn rebuild_frames(&mut self) {
        let pelvis_side = self.pelvis_side();
        let chest_side = (self.at(P::LeftShoulder) - self.at(P::RightShoulder))
            .normalized()
            .unwrap_or(pelvis_side);
        let chest_front = self.chest_front();
        for body in RagdollBody::ALL {
            let (from, to) = body.endpoints();
            let along = self.at(to) - self.at(from);
            let bone = body.bone();
            if let Some(side) = match body {
                RagdollBody::LeftUpperLeg => Some(0),
                RagdollBody::RightUpperLeg => Some(1),
                _ => None,
            } {
                self.frames[body.index()] = self.thigh_frame(body, side, along);
                continue;
            }
            let (standard_reference, reference) = match body {
                RagdollBody::LeftUpperArm
                | RagdollBody::LeftLowerArm
                | RagdollBody::LeftHand
                | RagdollBody::RightUpperArm
                | RagdollBody::RightLowerArm
                | RagdollBody::RightHand => (Vec3::new(0.0, 0.0, 1.0), chest_front),
                RagdollBody::Chest | RagdollBody::Head => (Vec3::new(1.0, 0.0, 0.0), chest_side),
                RagdollBody::Spine => (
                    Vec3::new(1.0, 0.0, 0.0),
                    (pelvis_side + chest_side)
                        .normalized()
                        .unwrap_or(pelvis_side),
                ),
                RagdollBody::LeftLowerLeg | RagdollBody::LeftFoot => (
                    Vec3::new(1.0, 0.0, 0.0),
                    self.frames[RagdollBody::LeftUpperLeg.index()].rotate(Vec3::new(1.0, 0.0, 0.0)),
                ),
                RagdollBody::RightLowerLeg | RagdollBody::RightFoot => (
                    Vec3::new(1.0, 0.0, 0.0),
                    self.frames[RagdollBody::RightUpperLeg.index()]
                        .rotate(Vec3::new(1.0, 0.0, 0.0)),
                ),
                _ => (Vec3::new(1.0, 0.0, 0.0), pelvis_side),
            };
            let frame = basis(bone.rest_direction(), standard_reference)
                .zip(basis(along, reference))
                .map(|(standard, world)| (world * standard.inverse()).normalized());
            self.frames[body.index()] = match frame {
                Some(frame) => frame,
                None => {
                    // Degenerate reference: carry the old frame along by the shortest swing.
                    let old = self.frames[body.index()];
                    let old_dir = old.rotate(bone.rest_direction());
                    (Quat::from_to(old_dir, along) * old).normalized()
                }
            };
        }
    }
}

impl RagdollSolver for XpbdRagdoll {
    fn backend(&self) -> RagdollBackend {
        RagdollBackend::Xpbd
    }

    fn mode(&self) -> RagdollMode {
        self.mode
    }

    fn step(&mut self, dt_s: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        self.pending_s = (self.pending_s + dt_s).min(0.25);
        while self.pending_s >= FIXED_STEP_S {
            self.pending_s -= FIXED_STEP_S;
            self.fixed_step();
        }
    }

    fn apply_impulse(&mut self, body: RagdollBody, impulse_ns: Vec3) {
        let (a, b) = body.endpoints();
        // The segment takes the blow as one body: both its points gain the same velocity.
        let mass_kg = point_mass_kg(a) + point_mass_kg(b);
        for point in [a, b] {
            let index = point.index();
            if self.pinned.iter().any(|(pinned, _)| *pinned == index) {
                continue;
            }
            self.velocities[index] = self.velocities[index] + impulse_ns * (1.0 / mass_kg);
        }
        self.calm_steps = 0;
    }

    fn apply_radial_blast(&mut self, origin: Vec3, strength_ns: f32, radius_m: f32) {
        for body in RagdollBody::ALL {
            let (a, b) = body.endpoints();
            let center = (self.at(a) + self.at(b)) * 0.5;
            let impulse = blast_impulse(origin, center, strength_ns, radius_m);
            if impulse.length() > 0.0 {
                self.apply_impulse(body, impulse);
            }
        }
    }

    fn point(&self, point: RagdollPoint) -> Vec3 {
        self.at(point)
    }

    fn body_frame(&self, body: RagdollBody) -> Quat {
        self.frames[body.index()]
    }

    fn body_velocity(&self, body: RagdollBody) -> Vec3 {
        let (a, b) = body.endpoints();
        (self.velocities[a.index()] + self.velocities[b.index()]) * 0.5
    }

    fn reflex_action(&self) -> ReflexAction {
        ReflexAction::Limp
    }

    fn is_settled(&self) -> bool {
        self.calm_steps >= SETTLE_STEPS
    }

    fn readback(&self) -> &Readback {
        &self.readback
    }
}
