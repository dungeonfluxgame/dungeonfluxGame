//! The production ragdoll backend over `rapier3d`: one dynamic capsule per body, framed by its
//! bone's standard turn so a joint's relative rotation is the bone's own turn from rest; knees
//! and elbows as hinges limited to forward folds (knees 0 to 145 degrees, elbows 0 to 150),
//! the spine, neck, shoulders, hips, wrists and ankles as limited three-axis joints with
//! damping motors; the terrain as a fixed triangle mesh sampled around the body. With
//! reflexes, the motors are muscles a [`ReflexController`] retargets every step. Rapier types
//! stay in this file.
use df_rig::{Quat, Vec3};
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::{
    ColliderBuilder, GenericJoint, GenericJointBuilder, Group, ImpulseJointHandle,
    InteractionGroups, InteractionTestMode, JointAxesMask, JointAxis, MotorModel, PhysicsWorld,
    RigidBodyBuilder, RigidBodyHandle, RigidBodyType,
};

use super::reflex::{BodySense, MusclePull, ReflexController, tissue_tone};
use super::{
    RAGDOLL_BODY_COUNT, RAGDOLL_POINT_COUNT, RagdollBackend, RagdollBody, RagdollMode,
    RagdollPoint, RagdollSetup, RagdollSolver, Readback, ReflexAction, blast_impulse,
};
use crate::error::AnimError;
use crate::rotation::{X_AXIS, Z_AXIS, rotation_vector};
use crate::terrain::{HeightFieldSurface, TerrainSurface};

const FIXED_STEP_S: f32 = 1.0 / 60.0;
const KNEE_MOST_RAD: f32 = 145.0 * std::f32::consts::PI / 180.0;
const ELBOW_MOST_RAD: f32 = 150.0 * std::f32::consts::PI / 180.0;
const SETTLE_SPEED: f32 = 0.06;
const SETTLE_SPIN: f32 = 0.35;
const SETTLE_STEPS: u32 = 20;
const SAFETY_FLOOR_HALF_WIDTH_M: f32 = 200.0;
const SAFETY_FLOOR_HALF_THICKNESS_M: f32 = 0.5;
const GROUND_GROUP: Group = Group::GROUP_2;
// The body's collision groups: the limbs' far segments collide with the trunk and the other
// limbs, so an arm or leg cannot pass through the body; segments that overlap where they meet
// (upper arms at the shoulders, thighs at the crotch) only meet the ground.
const UPPER_ARM_GROUP: Group = Group::GROUP_1;
const TRUNK_GROUP: Group = Group::GROUP_3;
const LEFT_ARM_GROUP: Group = Group::GROUP_4;
const RIGHT_ARM_GROUP: Group = Group::GROUP_5;
const LEFT_SHIN_GROUP: Group = Group::GROUP_6;
const RIGHT_SHIN_GROUP: Group = Group::GROUP_7;
const LEFT_THIGH_GROUP: Group = Group::GROUP_8;
const RIGHT_THIGH_GROUP: Group = Group::GROUP_9;
const ALL_BODY_GROUPS: Group = UPPER_ARM_GROUP
    .union(TRUNK_GROUP)
    .union(LEFT_ARM_GROUP)
    .union(RIGHT_ARM_GROUP)
    .union(LEFT_SHIN_GROUP)
    .union(RIGHT_SHIN_GROUP)
    .union(LEFT_THIGH_GROUP)
    .union(RIGHT_THIGH_GROUP);

/// What `body`'s capsule is, and what it collides with.
fn body_groups(body: RagdollBody) -> InteractionGroups {
    let arms = LEFT_ARM_GROUP.union(RIGHT_ARM_GROUP);
    let shins = LEFT_SHIN_GROUP.union(RIGHT_SHIN_GROUP);
    let thighs = LEFT_THIGH_GROUP.union(RIGHT_THIGH_GROUP);
    let (member, meets) = match body {
        RagdollBody::Hips | RagdollBody::Spine | RagdollBody::Chest | RagdollBody::Head => {
            (TRUNK_GROUP, arms.union(shins))
        }
        RagdollBody::LeftUpperArm | RagdollBody::RightUpperArm => (UPPER_ARM_GROUP, Group::NONE),
        RagdollBody::LeftLowerArm | RagdollBody::LeftHand => (
            LEFT_ARM_GROUP,
            TRUNK_GROUP
                .union(RIGHT_ARM_GROUP)
                .union(shins)
                .union(thighs),
        ),
        RagdollBody::RightLowerArm | RagdollBody::RightHand => (
            RIGHT_ARM_GROUP,
            TRUNK_GROUP.union(LEFT_ARM_GROUP).union(shins).union(thighs),
        ),
        RagdollBody::LeftLowerLeg | RagdollBody::LeftFoot => (
            LEFT_SHIN_GROUP,
            TRUNK_GROUP
                .union(arms)
                .union(RIGHT_SHIN_GROUP)
                .union(RIGHT_THIGH_GROUP),
        ),
        RagdollBody::RightLowerLeg | RagdollBody::RightFoot => (
            RIGHT_SHIN_GROUP,
            TRUNK_GROUP
                .union(arms)
                .union(LEFT_SHIN_GROUP)
                .union(LEFT_THIGH_GROUP),
        ),
        RagdollBody::LeftUpperLeg => (LEFT_THIGH_GROUP, arms.union(RIGHT_SHIN_GROUP)),
        RagdollBody::RightUpperLeg => (RIGHT_THIGH_GROUP, arms.union(LEFT_SHIN_GROUP)),
    };
    InteractionGroups::new(member, meets.union(GROUND_GROUP), InteractionTestMode::And)
}

fn vector(value: Vec3) -> Vector {
    Vector::new(value.x, value.y, value.z)
}

fn ours(value: Vector) -> Vec3 {
    Vec3::new(value.x, value.y, value.z)
}

fn rotation(value: Quat) -> Rotation {
    Rotation::from_xyzw(value.x, value.y, value.z, value.w).normalize()
}

fn our_rotation(value: &Rotation) -> Quat {
    Quat {
        x: value.x,
        y: value.y,
        z: value.z,
        w: value.w,
    }
    .normalized()
}

/// A joint's kind and its limits per angular axis (radians, in the parent bone's frame).
enum JointShape {
    /// Folds about the joint frame's x axis only; `frame` turns the bone's frame so its hinge
    /// is x.
    Hinge { frame: Quat, most_rad: f32 },
    /// Turns about all three axes within `[x, y, z]` ranges.
    Ball { limits: [[f32; 2]; 3] },
}

fn joint_shape(body: RagdollBody) -> JointShape {
    let ball = |limits| JointShape::Ball { limits };
    match body {
        RagdollBody::Hips => ball([[0.0; 2]; 3]),
        RagdollBody::Spine | RagdollBody::Chest => ball([[-0.4, 0.7], [-0.5, 0.5], [-0.4, 0.4]]),
        RagdollBody::Head => ball([[-0.7, 0.9], [-1.1, 1.1], [-0.6, 0.6]]),
        RagdollBody::LeftUpperArm => ball([[-1.0, 1.0], [-1.7, 0.7], [-1.7, 0.7]]),
        RagdollBody::RightUpperArm => ball([[-1.0, 1.0], [-0.7, 1.7], [-0.7, 1.7]]),
        RagdollBody::LeftHand | RagdollBody::RightHand => {
            ball([[-0.6, 0.6], [-1.0, 1.0], [-0.7, 0.7]])
        }
        RagdollBody::LeftUpperLeg => ball([[-2.0, 0.5], [-0.7, 0.7], [-0.35, 0.9]]),
        RagdollBody::RightUpperLeg => ball([[-2.0, 0.5], [-0.7, 0.7], [-0.9, 0.35]]),
        RagdollBody::LeftFoot | RagdollBody::RightFoot => {
            ball([[-0.7, 0.9], [-0.35, 0.35], [-0.35, 0.35]])
        }
        RagdollBody::LeftLowerLeg | RagdollBody::RightLowerLeg => JointShape::Hinge {
            frame: Quat::IDENTITY,
            most_rad: KNEE_MOST_RAD,
        },
        // The left forearm folds about -Y, the right about +Y: turn x onto each.
        RagdollBody::LeftLowerArm => JointShape::Hinge {
            frame: Quat::from_axis_angle(Z_AXIS, -std::f32::consts::FRAC_PI_2),
            most_rad: ELBOW_MOST_RAD,
        },
        RagdollBody::RightLowerArm => JointShape::Hinge {
            frame: Quat::from_axis_angle(Z_AXIS, std::f32::consts::FRAC_PI_2),
            most_rad: ELBOW_MOST_RAD,
        },
    }
}

/// The body that carries each point, and the point's place in that body's frame.
fn point_owner(point: RagdollPoint) -> RagdollBody {
    use RagdollPoint as P;
    match point {
        P::Hips => RagdollBody::Hips,
        P::Spine => RagdollBody::Spine,
        P::Chest => RagdollBody::Chest,
        P::Neck | P::HeadTop => RagdollBody::Head,
        P::LeftShoulder => RagdollBody::LeftUpperArm,
        P::LeftElbow => RagdollBody::LeftLowerArm,
        P::LeftWrist | P::LeftFingertip => RagdollBody::LeftHand,
        P::RightShoulder => RagdollBody::RightUpperArm,
        P::RightElbow => RagdollBody::RightLowerArm,
        P::RightWrist | P::RightFingertip => RagdollBody::RightHand,
        P::LeftHip => RagdollBody::LeftUpperLeg,
        P::LeftKnee => RagdollBody::LeftLowerLeg,
        P::LeftAnkle | P::LeftToe => RagdollBody::LeftFoot,
        P::RightHip => RagdollBody::RightUpperLeg,
        P::RightKnee => RagdollBody::RightLowerLeg,
        P::RightAnkle | P::RightToe => RagdollBody::RightFoot,
    }
}

fn holds_still_in_stagger(body: RagdollBody) -> bool {
    matches!(
        body,
        RagdollBody::Hips
            | RagdollBody::LeftUpperLeg
            | RagdollBody::LeftLowerLeg
            | RagdollBody::LeftFoot
            | RagdollBody::RightUpperLeg
            | RagdollBody::RightLowerLeg
            | RagdollBody::RightFoot
    )
}

/// The Rapier ragdoll (see the module).
pub struct RapierRagdoll {
    mode: RagdollMode,
    world: PhysicsWorld,
    bodies: [RigidBodyHandle; RAGDOLL_BODY_COUNT],
    /// Each body's joint to its parent (none for the hips).
    joints: [Option<ImpulseJointHandle>; RAGDOLL_BODY_COUNT],
    /// The protective reflexes driving the joints' motors, if any.
    reflex: Option<ReflexController>,
    /// The passive tone of a free body's tissue, which holds its joints whenever the reflexes
    /// leave the muscles slack (none in a stagger, whose motors hold the pose).
    tissue: Option<MusclePull>,
    terrain: HeightFieldSurface,
    /// Each point's place in its owner body's frame.
    point_offsets: [Vec3; RAGDOLL_POINT_COUNT],
    pending_s: f32,
    calm_steps: u32,
    readback: Readback,
}

impl RapierRagdoll {
    pub fn new(setup: &RagdollSetup<'_>) -> Result<Self, AnimError> {
        let pose = setup.pose;
        let scale = pose.scale() * pose.hip_height_m().max(1e-3) / 0.95;
        let terrain = setup.terrain_patch()?;
        let mut points = *pose.points();
        let frames = *pose.frames();
        let sink = RagdollBody::ALL
            .iter()
            .flat_map(|body| {
                let (a, b) = body.endpoints();
                [a, b].map(|point| (point, body.radius_m() * scale))
            })
            .map(|(point, radius)| {
                let at = points[point.index()];
                terrain.sample(at.x, at.z).height_y_m + radius - at.y
            })
            .fold(0.0_f32, f32::max);
        for point in &mut points {
            point.y += sink + 0.005;
        }
        let mut world = PhysicsWorld::new();
        world.integration_parameters.dt = FIXED_STEP_S;
        world.integration_parameters.num_solver_iterations = 8;
        world.colliders.insert(ground_collider(&terrain)?);
        world.colliders.insert(safety_floor(&terrain));

        let velocities = setup.point_velocities();
        let spins = setup.body_spins();
        let (linear_damping, angular_damping, joint_damping) = match setup.mode {
            RagdollMode::Collapse => (0.05, 0.8, 0.6),
            RagdollMode::Knockback => (0.05, 0.6, 1.5),
            RagdollMode::ActiveStagger { .. } => (0.3, 2.0, 0.0),
        };
        let front = frames[RagdollBody::Hips.index()].rotate(Z_AXIS);
        let mut centers = [Vec3::ZERO; RAGDOLL_BODY_COUNT];
        let bodies = RagdollBody::ALL.map(|body| {
            let (a, b) = body.endpoints();
            let (start, end) = (points[a.index()], points[b.index()]);
            let center = (start + end) * 0.5;
            centers[body.index()] = center;
            let frame = frames[body.index()];
            let half = frame.inverse().rotate(end - start) * 0.5;
            let mut linvel = (velocities[a.index()] + velocities[b.index()]) * 0.5;
            if setup.mode == RagdollMode::Collapse {
                // The knees give way forward and the hips sag, so the body crumples.
                linvel = linvel
                    + match body {
                        RagdollBody::LeftLowerLeg | RagdollBody::RightLowerLeg => front * 0.5,
                        RagdollBody::Hips | RagdollBody::Spine => front * -0.25,
                        _ => Vec3::ZERO,
                    };
            }
            let stays = matches!(setup.mode, RagdollMode::ActiveStagger { .. })
                && holds_still_in_stagger(body);
            let builder = if stays {
                RigidBodyBuilder::kinematic_position_based()
            } else {
                RigidBodyBuilder::dynamic()
                    .linvel(vector(linvel))
                    .angvel(vector(spins[body.index()]))
            };
            let handle = world.bodies.insert(
                builder
                    .pose(Pose::from_parts(vector(center), rotation(frame)))
                    .linear_damping(linear_damping)
                    .angular_damping(angular_damping)
                    .can_sleep(true)
                    .ccd_enabled(true),
            );
            let collider = ColliderBuilder::capsule_from_endpoints(
                vector(half * -1.0),
                vector(half),
                body.radius_m() * scale,
            )
            .mass(body.mass_kg())
            .friction(0.8)
            .restitution(0.05)
            .collision_groups(body_groups(body));
            world
                .colliders
                .insert_with_parent(collider, handle, &mut world.bodies);
            handle
        });
        let mut joints = [None; RAGDOLL_BODY_COUNT];
        for body in RagdollBody::ALL {
            let Some(parent) = body.parent() else {
                continue;
            };
            let anchor = points[body.endpoints().0.index()];
            let parent_frame = frames[parent.index()];
            let child_frame = frames[body.index()];
            let local_parent = parent_frame
                .inverse()
                .rotate(anchor - centers[parent.index()]);
            let local_child = child_frame.inverse().rotate(anchor - centers[body.index()]);
            let relative = (parent_frame.inverse() * child_frame).normalized();
            let joint = build_joint(
                body,
                relative,
                local_parent,
                local_child,
                setup.mode,
                joint_damping,
            );
            joints[body.index()] = Some(world.insert_impulse_joint(
                bodies[parent.index()],
                bodies[body.index()],
                joint,
            ));
        }
        let standing_hip_m = pose.hip_height_m() * pose.scale();
        let reflex = ReflexController::new(setup.reflex, standing_hip_m);
        let tissue = match setup.mode {
            RagdollMode::Collapse | RagdollMode::Knockback => Some(tissue_tone(standing_hip_m)),
            RagdollMode::ActiveStagger { .. } => None,
        };
        let point_offsets = RagdollPoint::ALL.map(|point| {
            let owner = point_owner(point);
            frames[owner.index()]
                .inverse()
                .rotate(points[point.index()] - centers[owner.index()])
        });
        Ok(Self {
            mode: setup.mode,
            world,
            bodies,
            joints,
            reflex,
            tissue,
            terrain,
            point_offsets,
            pending_s: 0.0,
            calm_steps: 0,
            readback: Readback::new(pose),
        })
    }

    fn body_pose(&self, body: RagdollBody) -> (Vec3, Quat) {
        let rigid = &self.world.bodies[self.bodies[body.index()]];
        (ours(rigid.translation()), our_rotation(rigid.rotation()))
    }

    fn fixed_step(&mut self) {
        self.drive_muscles();
        self.world.step();
        let calm = RagdollBody::ALL.iter().all(|body| {
            let rigid = &self.world.bodies[self.bodies[body.index()]];
            !rigid.is_dynamic()
                || rigid.is_sleeping()
                || (rigid.linvel().length() < SETTLE_SPEED && rigid.angvel().length() < SETTLE_SPIN)
        });
        self.calm_steps = if calm {
            self.calm_steps.saturating_add(1)
        } else {
            0
        };
    }
}

impl RapierRagdoll {
    /// Senses the body, lets the reflexes choose, and sets every joint's motor: the reflexes'
    /// pull, else the tissue's tone.
    fn drive_muscles(&mut self) {
        let pull = self.reflex.take().and_then(|mut reflex| {
            let pull = reflex.update(&self.sense(), FIXED_STEP_S);
            self.reflex = Some(reflex);
            pull
        });
        let Some(pull) = pull.or(self.tissue) else {
            return;
        };
        for body in RagdollBody::ALL {
            let Some(handle) = self.joints[body.index()] else {
                continue;
            };
            if let Some(joint) = self.world.impulse_joints.get_mut(handle, false) {
                set_muscle(&mut joint.data, body, &pull);
            }
        }
    }

    /// What the body senses now.
    fn sense(&self) -> BodySense {
        let chest = &self.world.bodies[self.bodies[RagdollBody::Chest.index()]];
        let (chest_at, chest_velocity) = (ours(chest.translation()), ours(chest.linvel()));
        let frames = RagdollBody::ALL
            .map(|body| our_rotation(self.world.bodies[self.bodies[body.index()]].rotation()));
        BodySense {
            frames,
            chest_velocity,
            chest_height_m: chest_at.y - self.terrain.sample(chest_at.x, chest_at.z).height_y_m,
        }
    }
}

/// Sets `body`'s joint motors to `pull`'s torque toward its goal.
fn set_muscle(joint: &mut GenericJoint, body: RagdollBody, pull: &MusclePull) {
    let index = body.index();
    let goal = pull.goals[index];
    let angles = match joint_shape(body) {
        JointShape::Hinge { frame, .. } => [hinge_fold(frame, goal), 0.0, 0.0],
        JointShape::Ball { .. } => ball_angles(goal),
    };
    let (stiffness, damping) = (pull.stiffness_nm[index], pull.damping_nms[index]);
    let axes: &[JointAxis] = match joint_shape(body) {
        JointShape::Hinge { .. } => &[JointAxis::AngX],
        JointShape::Ball { .. } => &[JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ],
    };
    for (axis, angle) in axes.iter().zip(angles) {
        joint
            .set_motor(*axis, angle, 0.0, stiffness, damping)
            .set_motor_model(*axis, MotorModel::ForceBased);
    }
}

/// A hinge's fold about its axis for relative turn `relative`, the hinge framed by `frame`.
fn hinge_fold(frame: Quat, relative: Quat) -> f32 {
    rotation_vector(frame.inverse() * relative * frame).dot(X_AXIS)
}

/// A ball joint's per-axis angles for relative turn `relative`, measured as Rapier's motors
/// measure them: twice the arcsine of each component of the shortest-way quaternion.
fn ball_angles(relative: Quat) -> [f32; 3] {
    let turn = relative.normalized();
    let sign = if turn.w < 0.0 { -1.0 } else { 1.0 };
    [turn.x, turn.y, turn.z].map(|part| 2.0 * (sign * part).clamp(-1.0, 1.0).asin())
}

/// The impulse joint hanging `body` from its parent, anchored at `local_parent` and
/// `local_child`, with the bone's starting turn `relative` as the stagger motors' goal.
fn build_joint(
    body: RagdollBody,
    relative: Quat,
    local_parent: Vec3,
    local_child: Vec3,
    mode: RagdollMode,
    joint_damping: f32,
) -> rapier3d::prelude::GenericJoint {
    let (stiffness, damping) = match mode {
        RagdollMode::ActiveStagger { motor_stiffness } => {
            let stiffness = motor_stiffness.max(0.0);
            (stiffness, 2.0 * stiffness.sqrt())
        }
        RagdollMode::Collapse | RagdollMode::Knockback => (0.0, joint_damping),
    };
    match joint_shape(body) {
        JointShape::Hinge { frame, most_rad } => {
            let fold = hinge_fold(frame, relative);
            GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES)
                .local_frame1(Pose::from_parts(vector(local_parent), rotation(frame)))
                .local_frame2(Pose::from_parts(vector(local_child), rotation(frame)))
                .limits(JointAxis::AngX, [0.0, most_rad])
                .set_motor(JointAxis::AngX, fold, 0.0, stiffness, damping)
                .contacts_enabled(false)
                .build()
        }
        JointShape::Ball { limits } => {
            let goal = ball_angles(relative);
            let mut builder = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES)
                .local_anchor1(vector(local_parent))
                .local_anchor2(vector(local_child))
                .contacts_enabled(false);
            for (axis, (range, target)) in [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ]
                .into_iter()
                .zip(limits.into_iter().zip(goal))
            {
                builder = builder
                    .limits(axis, range)
                    .set_motor(axis, target, 0.0, stiffness, damping);
            }
            builder.build()
        }
    }
}

/// The terrain patch as a fixed triangle mesh in the ground group.
/// A broad slab level with the patch's lowest point, so a body thrown off the patch lands
/// instead of falling forever.
fn safety_floor(terrain: &HeightFieldSurface) -> ColliderBuilder {
    let (columns, rows) = terrain.size();
    let lowest = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| terrain.height_at(column, row)))
        .fold(f32::MAX, f32::min);
    let (origin_x, origin_z) = terrain.origin();
    let cell = terrain.cell_m();
    let center = Vector::new(
        origin_x + 0.5 * cell * columns as f32,
        lowest - SAFETY_FLOOR_HALF_THICKNESS_M,
        origin_z + 0.5 * cell * rows as f32,
    );
    ColliderBuilder::cuboid(
        SAFETY_FLOOR_HALF_WIDTH_M,
        SAFETY_FLOOR_HALF_THICKNESS_M,
        SAFETY_FLOOR_HALF_WIDTH_M,
    )
    .translation(center)
    .friction(0.8)
    .restitution(0.05)
    .collision_groups(InteractionGroups::new(
        GROUND_GROUP,
        ALL_BODY_GROUPS,
        InteractionTestMode::And,
    ))
}

fn ground_collider(terrain: &HeightFieldSurface) -> Result<ColliderBuilder, AnimError> {
    let (columns, rows) = terrain.size();
    let (origin_x, origin_z) = terrain.origin();
    let cell = terrain.cell_m();
    let vertices: Vec<Vector> = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .map(|(column, row)| {
            Vector::new(
                origin_x + column as f32 * cell,
                terrain.height_at(column, row),
                origin_z + row as f32 * cell,
            )
        })
        .collect();
    let index = |column: usize, row: usize| u32::try_from(row * columns + column).ok();
    let mut triangles = Vec::with_capacity((columns - 1) * (rows - 1) * 2);
    for row in 0..rows - 1 {
        for column in 0..columns - 1 {
            let (Some(a), Some(b), Some(c), Some(d)) = (
                index(column, row),
                index(column + 1, row),
                index(column, row + 1),
                index(column + 1, row + 1),
            ) else {
                return Err(AnimError::TerrainMesh);
            };
            triangles.push([a, c, b]);
            triangles.push([b, c, d]);
        }
    }
    Ok(ColliderBuilder::trimesh(vertices, triangles)
        .map_err(|_| AnimError::TerrainMesh)?
        .friction(0.8)
        .restitution(0.05)
        .collision_groups(InteractionGroups::new(
            GROUND_GROUP,
            ALL_BODY_GROUPS,
            InteractionTestMode::And,
        )))
}

impl RagdollSolver for RapierRagdoll {
    fn backend(&self) -> RagdollBackend {
        RagdollBackend::Rapier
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
        let rigid = &mut self.world.bodies[self.bodies[body.index()]];
        if rigid.body_type() == RigidBodyType::Dynamic {
            rigid.apply_impulse(vector(impulse_ns), true);
        }
        self.calm_steps = 0;
    }

    fn apply_radial_blast(&mut self, origin: Vec3, strength_ns: f32, radius_m: f32) {
        for body in RagdollBody::ALL {
            let (center, _) = self.body_pose(body);
            let impulse = blast_impulse(origin, center, strength_ns, radius_m);
            if impulse.length() > 0.0 {
                self.apply_impulse(body, impulse);
            }
        }
    }

    fn point(&self, point: RagdollPoint) -> Vec3 {
        let (center, frame) = self.body_pose(point_owner(point));
        center + frame.rotate(self.point_offsets[point.index()])
    }

    fn body_frame(&self, body: RagdollBody) -> Quat {
        self.body_pose(body).1
    }

    fn body_velocity(&self, body: RagdollBody) -> Vec3 {
        ours(self.world.bodies[self.bodies[body.index()]].linvel())
    }

    fn is_settled(&self) -> bool {
        self.calm_steps >= SETTLE_STEPS
    }

    fn reflex_action(&self) -> ReflexAction {
        self.reflex
            .as_ref()
            .map_or(ReflexAction::Limp, ReflexController::action)
    }

    fn readback(&self) -> &Readback {
        &self.readback
    }
}
