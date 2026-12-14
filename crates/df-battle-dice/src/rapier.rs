//! The Rapier adapter of [`DiceTumble`] (pure Rust `rapier3d`, built for the native host and the
//! page's WebAssembly alike). Every Rapier, parry and glam type and call stays in this module.
//! Each throw builds its own small physics world (a felt floor, four walls and a lid) and steps it
//! on the calling thread with Rapier's enhanced determinism, so the same launches give the same
//! tumble on every build and target.

use std::sync::OnceLock;

use rapier3d::prelude::{
    CoefficientCombineRule, ColliderBuilder, Pose as RapierPose, RigidBodyBuilder, RigidBodyHandle,
    SharedShape, Vector,
};
use rapier3d::prelude::{PhysicsWorld, Rotation};

use crate::playback::Pose;
use crate::solids::Solid;
use crate::throw::{DiceTumble, Launch, MAXIMUM_TRACK_FRAMES, Tumble, TumbleError};
use crate::wire::{DIE_RADIUS_MM, DieKind, TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM};

/// One physics step per track frame: 60 steps a second.
const STEP_S: f32 = 1.0 / 60.0;
/// Solver iterations per step: enough that a die resting on another stays still.
const SOLVER_ITERATIONS: usize = 8;
/// Gravity times this: the tray is four times a real dice tray, and twice gravity gives its
/// tumbles a real throw's lively but readable timing (a die rests in about 0.8 s).
const GRAVITY_FACTOR: f32 = 2.0;
const GRAVITY_M_PER_S2: f32 = 9.81;
/// The tray's walls and lid are this high above the felt, in metres: taller than they are drawn,
/// so no die leaves the tray.
const ENCLOSURE_HEIGHT_M: f32 = 3.0;
/// Thickness of the floor, walls and lid, in metres.
const SLAB_M: f32 = 0.5;
/// The rounding of a die's edges and corners, in metres.
const DIE_ROUNDING_M: f32 = 0.02;
const DIE_DENSITY: f32 = 1.0;
const DIE_FRICTION: f32 = 0.3;
const DIE_RESTITUTION: f32 = 0.45;
const DIE_LINEAR_DAMPING: f32 = 0.05;
const DIE_ANGULAR_DAMPING: f32 = 0.15;
const FELT_FRICTION: f32 = 0.5;
const FELT_RESTITUTION: f32 = 0.2;
const WALL_FRICTION: f32 = 0.3;
const WALL_RESTITUTION: f32 = 0.5;
/// A die moving slower than these for [`RESTING_FRAMES`] frames in a row rests.
const RESTING_SPEED_M_PER_S: f32 = 0.02;
const RESTING_SPIN_RAD_PER_S: f32 = 0.1;
/// A third of a second: a die rocking on an edge passes through stillness faster than this.
const RESTING_FRAMES: usize = 20;

/// Tumbles dice with Rapier physics.
#[derive(Debug, Default)]
pub struct RapierTumbler;

impl RapierTumbler {
    pub fn new() -> Self {
        Self
    }
}

impl DiceTumble for RapierTumbler {
    fn tumble(&self, launches: &[Launch]) -> Result<Tumble, TumbleError> {
        let mut world = tray_world();
        let mut dice = Vec::with_capacity(launches.len());
        for launch in launches {
            dice.push(add_die(&mut world, launch)?);
        }
        let mut paths: Vec<Vec<Pose>> = (0..dice.len())
            .map(|_| Vec::with_capacity(MAXIMUM_TRACK_FRAMES))
            .collect();
        let mut resting_frames = vec![0_usize; dice.len()];
        for _ in 0..MAXIMUM_TRACK_FRAMES {
            for ((path, still), die) in paths.iter_mut().zip(&mut resting_frames).zip(&dice) {
                let (pose, resting) = observe(&world, *die);
                path.push(pose);
                *still = if resting { *still + 1 } else { 0 };
            }
            if resting_frames.iter().all(|still| *still >= RESTING_FRAMES) {
                break;
            }
            world.step();
        }
        Ok(Tumble { paths })
    }
}

/// A fresh world holding the felt floor, the four walls and the lid, as fixed slabs.
fn tray_world() -> PhysicsWorld {
    let mut world = PhysicsWorld::new();
    world.gravity = Vector::new(0.0, -GRAVITY_M_PER_S2 * GRAVITY_FACTOR, 0.0);
    world.integration_parameters.dt = STEP_S;
    world.integration_parameters.num_solver_iterations = SOLVER_ITERATIONS;
    let (length, width) = (TRAY_HALF_LENGTH_MM / 1000.0, TRAY_HALF_WIDTH_MM / 1000.0);
    let (slab, high) = (SLAB_M / 2.0, ENCLOSURE_HEIGHT_M / 2.0);
    let outer = [length + SLAB_M, width + SLAB_M];
    let floor = [outer[0], slab, outer[1]];
    let end_wall = [slab, high, outer[1]];
    let side_wall = [outer[0], high, slab];
    let slabs = [
        ([0.0, -slab, 0.0], floor, FELT_FRICTION, FELT_RESTITUTION),
        (
            [0.0, ENCLOSURE_HEIGHT_M + slab, 0.0],
            floor,
            WALL_FRICTION,
            WALL_RESTITUTION,
        ),
        (
            [length + slab, high, 0.0],
            end_wall,
            WALL_FRICTION,
            WALL_RESTITUTION,
        ),
        (
            [-length - slab, high, 0.0],
            end_wall,
            WALL_FRICTION,
            WALL_RESTITUTION,
        ),
        (
            [0.0, high, width + slab],
            side_wall,
            WALL_FRICTION,
            WALL_RESTITUTION,
        ),
        (
            [0.0, high, -width - slab],
            side_wall,
            WALL_FRICTION,
            WALL_RESTITUTION,
        ),
    ];
    for ([x, y, z], [hx, hy, hz], friction, restitution) in slabs {
        let slab = ColliderBuilder::cuboid(hx, hy, hz)
            .translation(Vector::new(x, y, z))
            .friction(friction)
            .restitution(restitution)
            .friction_combine_rule(CoefficientCombineRule::GeometricMean)
            .restitution_combine_rule(CoefficientCombineRule::Max);
        world.insert_collider(slab, None);
    }
    world
}

fn add_die(world: &mut PhysicsWorld, launch: &Launch) -> Result<RigidBodyHandle, TumbleError> {
    let shape = cached_die_shape(launch.kind)?;
    let [x, y, z] = launch.position_m;
    let [qx, qy, qz, qw] = launch.rotation;
    let body = RigidBodyBuilder::dynamic()
        .pose(RapierPose::from_parts(
            Vector::new(x, y, z),
            Rotation::from_xyzw(qx, qy, qz, qw).normalize(),
        ))
        .linvel(Vector::from_array(launch.velocity_m_per_s))
        .angvel(Vector::from_array(launch.spin_rad_per_s))
        .linear_damping(DIE_LINEAR_DAMPING)
        .angular_damping(DIE_ANGULAR_DAMPING)
        .ccd_enabled(true)
        .can_sleep(true);
    let collider = ColliderBuilder::new(shape)
        .density(DIE_DENSITY)
        .friction(DIE_FRICTION)
        .restitution(DIE_RESTITUTION)
        .friction_combine_rule(CoefficientCombineRule::GeometricMean)
        .restitution_combine_rule(CoefficientCombineRule::Max);
    Ok(world.insert(body, collider).0)
}

/// The die's pose now, and whether it is still enough to count toward resting.
fn observe(world: &PhysicsWorld, die: RigidBodyHandle) -> (Pose, bool) {
    let Some(body) = world.bodies.get(die) else {
        return (
            Pose {
                position_m: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            true,
        );
    };
    let position = body.translation();
    let rotation = body.rotation();
    let pose = Pose {
        position_m: position.to_array(),
        rotation: [rotation.x, rotation.y, rotation.z, rotation.w],
    };
    let resting = body.is_sleeping()
        || (body.linvel().length_squared() < RESTING_SPEED_M_PER_S * RESTING_SPEED_M_PER_S
            && body.angvel().length_squared() < RESTING_SPIN_RAD_PER_S * RESTING_SPIN_RAD_PER_S);
    (pose, resting)
}

fn die_shape_slot(kind: DieKind) -> usize {
    match kind {
        DieKind::D4 => 0,
        DieKind::D6 => 1,
        DieKind::D8 => 2,
        DieKind::D10 => 3,
        DieKind::D12 => 4,
        DieKind::D20 => 5,
        DieKind::Percentile => 6,
    }
}

/// The die's rounded convex hull, built once per [`DieKind`] and shared across all throws. The
/// corners are pulled in by the rounding so the rounded die keeps the drawn die's size; a plain
/// hull stands in if the rounded one cannot be built.
fn cached_die_shape(kind: DieKind) -> Result<SharedShape, TumbleError> {
    static DIE_SHAPES: [OnceLock<Option<SharedShape>>; 7] = [const { OnceLock::new() }; 7];
    DIE_SHAPES[die_shape_slot(kind)]
        .get_or_init(|| {
            let radius_m = DIE_RADIUS_MM / 1000.0;
            let points = |scale: f32| -> Vec<Vector> {
                Solid::cached(kind)
                    .corners
                    .iter()
                    .map(|corner| Vector::from_array(corner.map(|axis| axis * scale)))
                    .collect()
            };
            SharedShape::round_convex_hull(&points(radius_m - DIE_ROUNDING_M), DIE_ROUNDING_M)
                .or_else(|| SharedShape::convex_hull(&points(radius_m)))
        })
        .clone()
        .ok_or_else(|| TumbleError::InvalidShape {
            kind,
            cause: "the convex hull of its corners is degenerate".to_owned(),
        })
}

#[cfg(test)]
mod cache_tests {
    use super::{RapierTumbler, cached_die_shape};
    use crate::throw::{DiceTumble, Launch};
    use crate::wire::DieKind;

    #[test]
    fn die_shapes_build_for_every_kind_and_repeated_tumbles_match() {
        for kind in DieKind::ALL {
            assert!(cached_die_shape(kind).is_ok(), "{kind:?} shape builds");
        }
        let tumbler = RapierTumbler::new();
        let launches: Vec<Launch> = DieKind::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, kind)| Launch {
                kind,
                position_m: [-0.8 + idx as f32 * 0.25, 0.9, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                velocity_m_per_s: [0.4, -0.2, 0.3],
                spin_rad_per_s: [3.0, 2.0, 1.0],
            })
            .collect();
        let first = tumbler.tumble(&launches).expect("first tumble");
        let second = tumbler.tumble(&launches).expect("second tumble");
        assert_eq!(first.paths.len(), DieKind::ALL.len());
        assert_eq!(first.paths, second.paths, "same launches, same tumble");
    }
}
