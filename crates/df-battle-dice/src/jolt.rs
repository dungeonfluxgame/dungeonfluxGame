//! The Jolt Physics adapter of [`DiceTumble`] (Jolt 5.0 through JoltC, crate `joltc-sys`). Every
//! Jolt type and call stays in this module. Each throw builds its own small physics system (a felt
//! floor, four walls and a lid) and steps it on the calling thread with no worker threads, so the
//! same launches always give the same tumble.

use std::ffi::{CStr, c_uint, c_void};
use std::ptr;
use std::sync::OnceLock;

use joltc_sys::{
    JPC_ACTIVATION_ACTIVATE, JPC_ACTIVATION_DONT_ACTIVATE, JPC_BodyCreationSettings, JPC_BodyID,
    JPC_BodyInterface, JPC_BodyInterface_CreateAndAddBody, JPC_BodyInterface_DestroyBody,
    JPC_BodyInterface_GetAngularVelocity, JPC_BodyInterface_GetLinearVelocity,
    JPC_BodyInterface_GetPositionAndRotation, JPC_BodyInterface_IsActive,
    JPC_BodyInterface_RemoveBody, JPC_BoxShapeSettings, JPC_BoxShapeSettings_Create,
    JPC_BroadPhaseLayer, JPC_BroadPhaseLayerInterface, JPC_BroadPhaseLayerInterface_delete,
    JPC_BroadPhaseLayerInterface_new, JPC_BroadPhaseLayerInterfaceFns, JPC_ConvexHullShapeSettings,
    JPC_ConvexHullShapeSettings_Create, JPC_FactoryInit, JPC_JobSystemThreadPool,
    JPC_JobSystemThreadPool_delete, JPC_JobSystemThreadPool_new3, JPC_MAX_PHYSICS_BARRIERS,
    JPC_MAX_PHYSICS_JOBS, JPC_MOTION_QUALITY_LINEAR_CAST, JPC_MOTION_TYPE_DYNAMIC,
    JPC_MOTION_TYPE_STATIC, JPC_ObjectLayer, JPC_ObjectLayerPairFilter,
    JPC_ObjectLayerPairFilter_delete, JPC_ObjectLayerPairFilter_new, JPC_ObjectLayerPairFilterFns,
    JPC_ObjectVsBroadPhaseLayerFilter, JPC_ObjectVsBroadPhaseLayerFilter_delete,
    JPC_ObjectVsBroadPhaseLayerFilter_new, JPC_ObjectVsBroadPhaseLayerFilterFns, JPC_PhysicsSystem,
    JPC_PhysicsSystem_GetBodyInterface, JPC_PhysicsSystem_Init, JPC_PhysicsSystem_Update,
    JPC_PhysicsSystem_delete, JPC_PhysicsSystem_new, JPC_Quat, JPC_RVec3,
    JPC_RegisterDefaultAllocator, JPC_RegisterTypes, JPC_Shape, JPC_String, JPC_String_c_str,
    JPC_String_delete, JPC_TempAllocatorImpl, JPC_TempAllocatorImpl_delete,
    JPC_TempAllocatorImpl_new, JPC_Vec3,
};

use crate::playback::Pose;
use crate::solids::Solid;
use crate::throw::{DiceTumble, Launch, MAXIMUM_TRACK_FRAMES, Tumble, TumbleError};
use crate::wire::{DIE_RADIUS_MM, DieKind, TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM};

const STILL_LAYER: JPC_ObjectLayer = 0;
const MOVING_LAYER: JPC_ObjectLayer = 1;
const STILL_BROAD_LAYER: JPC_BroadPhaseLayer = 0;
const MOVING_BROAD_LAYER: JPC_BroadPhaseLayer = 1;
const BROAD_LAYERS: c_uint = 2;

/// Physics steps per track frame: 120 steps a second.
const STEPS_PER_FRAME: usize = 2;
const STEP_S: f32 = 1.0 / 120.0;
/// Gravity times this: the tray is four times a real dice tray, so four times gravity keeps a
/// real throw's timing.
const GRAVITY_FACTOR: f32 = 4.0;
/// The tray's walls and lid are this high above the felt, in metres: taller than they are drawn,
/// so no die leaves the tray.
const ENCLOSURE_HEIGHT_M: f32 = 3.0;
/// Thickness of the floor, walls and lid, in metres.
const SLAB_M: f32 = 0.5;
/// The rounding of a die's edges and corners, in metres.
const DIE_ROUNDING_M: f32 = 0.02;
const DIE_FRICTION: f32 = 0.45;
const DIE_RESTITUTION: f32 = 0.35;
const DIE_LINEAR_DAMPING: f32 = 0.1;
const DIE_ANGULAR_DAMPING: f32 = 0.3;
const FELT_FRICTION: f32 = 0.7;
const FELT_RESTITUTION: f32 = 0.2;
const WALL_FRICTION: f32 = 0.3;
const WALL_RESTITUTION: f32 = 0.5;
/// A die moving slower than these for [`RESTING_FRAMES`] frames in a row rests.
const RESTING_SPEED_M_PER_S: f32 = 0.02;
const RESTING_SPIN_RAD_PER_S: f32 = 0.1;
/// A third of a second: a die rocking on an edge passes through stillness faster than this.
const RESTING_FRAMES: usize = 20;
/// Bodies, pairs and contacts one tray holds at most (the dice and six slabs).
const MOST_BODIES: c_uint = 32;
const MOST_PAIRS: c_uint = 512;
const MOST_CONTACTS: c_uint = 512;
/// The scratch memory of one physics step, in bytes.
const SCRATCH_BYTES: c_uint = 4 * 1024 * 1024;

/// Tumbles dice with Jolt Physics.
#[derive(Debug, Default)]
pub struct JoltTumbler;

impl JoltTumbler {
    pub fn new() -> Self {
        Self
    }
}

impl DiceTumble for JoltTumbler {
    fn tumble(&self, launches: &[Launch]) -> Result<Tumble, TumbleError> {
        initialize_jolt();
        let mut tray = Tray::new();
        let mut dice = Vec::with_capacity(launches.len());
        for launch in launches {
            dice.push(tray.add_die(launch)?);
        }
        let mut paths: Vec<Vec<Pose>> = (0..dice.len())
            .map(|_| Vec::with_capacity(MAXIMUM_TRACK_FRAMES))
            .collect();
        let mut resting_frames = vec![0_usize; dice.len()];
        for _ in 0..MAXIMUM_TRACK_FRAMES {
            for (path, die) in paths.iter_mut().zip(&dice) {
                path.push(tray.pose(*die));
            }
            for (still, die) in resting_frames.iter_mut().zip(&dice) {
                *still = if tray.is_resting(*die) { *still + 1 } else { 0 };
            }
            if resting_frames.iter().all(|still| *still >= RESTING_FRAMES) {
                break;
            }
            for _ in 0..STEPS_PER_FRAME {
                tray.step();
            }
        }
        Ok(Tumble { paths })
    }
}

/// Jolt's allocator, factory and shape types, set up once for the process.
fn initialize_jolt() {
    static INITIALIZED: OnceLock<()> = OnceLock::new();
    // SAFETY: Jolt's process-wide setup, run exactly once before any other Jolt call.
    INITIALIZED.get_or_init(|| unsafe {
        JPC_RegisterDefaultAllocator();
        JPC_FactoryInit();
        JPC_RegisterTypes();
    });
}

/// The three immutable tray enclosure box shapes (floor/lid, +/-X walls, +/-Z walls), built once
/// and shared across all throws for the lifetime of the process.
fn cached_tray_shapes() -> &'static [usize; 3] {
    static TRAY_SHAPES: OnceLock<[usize; 3]> = OnceLock::new();
    TRAY_SHAPES.get_or_init(|| {
        initialize_jolt();
        let (length, width) = (TRAY_HALF_LENGTH_MM / 1000.0, TRAY_HALF_WIDTH_MM / 1000.0);
        let (slab, high) = (SLAB_M / 2.0, ENCLOSURE_HEIGHT_M / 2.0);
        let outer = [length + SLAB_M, width + SLAB_M];
        let half_extents = [
            [outer[0], slab, outer[1]],
            [slab, high, outer[1]],
            [outer[0], high, slab],
        ];
        half_extents.map(|half| {
            let settings = JPC_BoxShapeSettings {
                HalfExtent: vector(half),
                ..Default::default()
            };
            let mut shape: *mut JPC_Shape = ptr::null_mut();
            let mut error: *mut JPC_String = ptr::null_mut();
            // SAFETY: Jolt is initialized (`initialize_jolt`); `settings` lives through the call.
            // The returned immutable `JPC_Shape` retains refcount >= 1 for the process lifetime so
            // any `Tray` body may safely reference it without releasing our static reference.
            unsafe {
                if !JPC_BoxShapeSettings_Create(&settings, &mut shape, &mut error) {
                    release_error(error);
                    return 0;
                }
            }
            shape as usize
        })
    })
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

/// Immutable convex hull shape for `kind`, built once per [`DieKind`] and shared across all
/// throws.
fn cached_die_shape(kind: DieKind) -> Result<*const JPC_Shape, TumbleError> {
    static DIE_SHAPES: [OnceLock<Result<usize, String>>; 7] = [const { OnceLock::new() }; 7];
    let entry = DIE_SHAPES[die_shape_slot(kind)].get_or_init(|| {
        initialize_jolt();
        let radius_m = DIE_RADIUS_MM / 1000.0;
        let points: Vec<JPC_Vec3> = Solid::cached(kind)
            .corners
            .iter()
            .map(|corner| vector(corner.map(|axis| axis * radius_m)))
            .collect();
        let settings = JPC_ConvexHullShapeSettings {
            Points: points.as_ptr(),
            PointsLen: points.len(),
            MaxConvexRadius: DIE_ROUNDING_M,
            ..Default::default()
        };
        let mut shape: *mut JPC_Shape = ptr::null_mut();
        let mut error: *mut JPC_String = ptr::null_mut();
        // SAFETY: Jolt is initialized (`initialize_jolt`); `points` outlives the call; on success
        // the immutable convex-hull `JPC_Shape` retains its static reference for the process
        // lifetime; on failure Jolt hands us the error string to free.
        unsafe {
            if !JPC_ConvexHullShapeSettings_Create(&settings, &mut shape, &mut error) {
                let cause = if error.is_null() {
                    "no reason given".to_owned()
                } else {
                    CStr::from_ptr(JPC_String_c_str(error))
                        .to_string_lossy()
                        .into_owned()
                };
                release_error(error);
                return Err(cause);
            }
        }
        Ok(shape as usize)
    });
    match entry {
        Ok(addr) => Ok(*addr as *const JPC_Shape),
        Err(cause) => Err(TumbleError::InvalidShape {
            kind,
            cause: cause.clone(),
        }),
    }
}

/// One throw's physics system and everything it needs, freed together.
struct Tray {
    system: *mut JPC_PhysicsSystem,
    bodies: *mut JPC_BodyInterface,
    scratch: *mut JPC_TempAllocatorImpl,
    jobs: *mut JPC_JobSystemThreadPool,
    broad_layers: *mut JPC_BroadPhaseLayerInterface,
    object_broad_filter: *mut JPC_ObjectVsBroadPhaseLayerFilter,
    object_filter: *mut JPC_ObjectLayerPairFilter,
    added: Vec<JPC_BodyID>,
}

impl Tray {
    fn new() -> Self {
        // SAFETY: Jolt is initialized (`initialize_jolt`); every object made here is owned by
        // the tray and freed in `Drop`, the system after the objects it was given.
        unsafe {
            let scratch = JPC_TempAllocatorImpl_new(SCRATCH_BYTES);
            // No worker threads: the calling thread runs every job, in a fixed order.
            let jobs = JPC_JobSystemThreadPool_new3(
                JPC_MAX_PHYSICS_JOBS as c_uint,
                JPC_MAX_PHYSICS_BARRIERS as c_uint,
                0,
            );
            let broad_layers = JPC_BroadPhaseLayerInterface_new(ptr::null(), BROAD_LAYER_FNS);
            let object_broad_filter =
                JPC_ObjectVsBroadPhaseLayerFilter_new(ptr::null_mut(), OBJECT_BROAD_FNS);
            let object_filter = JPC_ObjectLayerPairFilter_new(ptr::null_mut(), OBJECT_PAIR_FNS);
            let system = JPC_PhysicsSystem_new();
            JPC_PhysicsSystem_Init(
                system,
                MOST_BODIES,
                0,
                MOST_PAIRS,
                MOST_CONTACTS,
                broad_layers,
                object_broad_filter,
                object_filter,
            );
            let bodies = JPC_PhysicsSystem_GetBodyInterface(system);
            let mut tray = Self {
                system,
                bodies,
                scratch,
                jobs,
                broad_layers,
                object_broad_filter,
                object_filter,
                added: Vec::with_capacity(18),
            };
            tray.add_enclosure();
            tray
        }
    }

    /// The felt floor, the four walls and the lid, as still slabs.
    fn add_enclosure(&mut self) {
        let (length, width) = (TRAY_HALF_LENGTH_MM / 1000.0, TRAY_HALF_WIDTH_MM / 1000.0);
        let (slab, high) = (SLAB_M / 2.0, ENCLOSURE_HEIGHT_M / 2.0);
        let shapes = cached_tray_shapes();
        let slabs = [
            (
                [0.0, -slab, 0.0],
                shapes[0],
                FELT_FRICTION,
                FELT_RESTITUTION,
            ),
            (
                [0.0, ENCLOSURE_HEIGHT_M + slab, 0.0],
                shapes[0],
                WALL_FRICTION,
                WALL_RESTITUTION,
            ),
            (
                [length + slab, high, 0.0],
                shapes[1],
                WALL_FRICTION,
                WALL_RESTITUTION,
            ),
            (
                [-length - slab, high, 0.0],
                shapes[1],
                WALL_FRICTION,
                WALL_RESTITUTION,
            ),
            (
                [0.0, high, width + slab],
                shapes[2],
                WALL_FRICTION,
                WALL_RESTITUTION,
            ),
            (
                [0.0, high, -width - slab],
                shapes[2],
                WALL_FRICTION,
                WALL_RESTITUTION,
            ),
        ];
        for (middle, shape_addr, friction, restitution) in slabs {
            if shape_addr == 0 {
                continue;
            }
            let shape = shape_addr as *const JPC_Shape;
            // SAFETY: `shape` is a process-static immutable `JPC_Shape` from `cached_tray_shapes`;
            // `JPC_BodyInterface_CreateAndAddBody` adds its own refcount (released on `Drop`),
            // leaving our cached static reference intact.
            unsafe {
                let body = JPC_BodyCreationSettings {
                    Position: real_vector(middle),
                    MotionType: JPC_MOTION_TYPE_STATIC,
                    ObjectLayer: STILL_LAYER,
                    Shape: shape,
                    Friction: friction,
                    Restitution: restitution,
                    ..Default::default()
                };
                let id = JPC_BodyInterface_CreateAndAddBody(
                    self.bodies,
                    &body,
                    JPC_ACTIVATION_DONT_ACTIVATE,
                );
                self.added.push(id);
            }
        }
    }

    fn add_die(&mut self, launch: &Launch) -> Result<JPC_BodyID, TumbleError> {
        let shape = cached_die_shape(launch.kind)?;
        // SAFETY: `shape` is a process-static immutable convex-hull `JPC_Shape` from
        // `cached_die_shape`; `JPC_BodyInterface_CreateAndAddBody` takes its own refcount and
        // releases it when `Tray::drop` destroys the body, leaving the cached shape alive.
        unsafe {
            let [x, y, z, w] = launch.rotation;
            let body = JPC_BodyCreationSettings {
                Position: real_vector(launch.position_m),
                Rotation: JPC_Quat { x, y, z, w },
                LinearVelocity: vector(launch.velocity_m_per_s),
                AngularVelocity: vector(launch.spin_rad_per_s),
                MotionType: JPC_MOTION_TYPE_DYNAMIC,
                MotionQuality: JPC_MOTION_QUALITY_LINEAR_CAST,
                ObjectLayer: MOVING_LAYER,
                Shape: shape,
                AllowSleeping: true,
                Friction: DIE_FRICTION,
                Restitution: DIE_RESTITUTION,
                LinearDamping: DIE_LINEAR_DAMPING,
                AngularDamping: DIE_ANGULAR_DAMPING,
                GravityFactor: GRAVITY_FACTOR,
                ..Default::default()
            };
            let id =
                JPC_BodyInterface_CreateAndAddBody(self.bodies, &body, JPC_ACTIVATION_ACTIVATE);
            self.added.push(id);
            Ok(id)
        }
    }

    fn step(&mut self) {
        // SAFETY: the system, scratch memory and job system are this tray's and alive. The
        // update's error flags only report full body or contact buffers, which a tray of at
        // most `MOST_BODIES` never fills.
        unsafe {
            JPC_PhysicsSystem_Update(self.system, STEP_S, 1, self.scratch, self.jobs);
        }
    }

    fn pose(&self, die: JPC_BodyID) -> Pose {
        let mut position = real_vector([0.0; 3]);
        let mut rotation = JPC_Quat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        };
        // SAFETY: `die` is a body of this tray's system, added and never removed before `Drop`.
        unsafe {
            JPC_BodyInterface_GetPositionAndRotation(
                self.bodies,
                die,
                &mut position,
                &mut rotation,
            );
        }
        Pose {
            position_m: [position.x as f32, position.y as f32, position.z as f32],
            rotation: [rotation.x, rotation.y, rotation.z, rotation.w],
        }
    }

    fn is_resting(&self, die: JPC_BodyID) -> bool {
        const RESTING_SPEED_SQ: f32 = RESTING_SPEED_M_PER_S * RESTING_SPEED_M_PER_S;
        const RESTING_SPIN_SQ: f32 = RESTING_SPIN_RAD_PER_S * RESTING_SPIN_RAD_PER_S;
        let length_sq =
            |vector: JPC_Vec3| vector.x * vector.x + vector.y * vector.y + vector.z * vector.z;
        // SAFETY: as in `pose`.
        unsafe {
            if !JPC_BodyInterface_IsActive(self.bodies, die) {
                return true;
            }
            let speed = JPC_BodyInterface_GetLinearVelocity(self.bodies, die);
            if length_sq(speed) >= RESTING_SPEED_SQ {
                return false;
            }
            let spin = JPC_BodyInterface_GetAngularVelocity(self.bodies, die);
            length_sq(spin) < RESTING_SPIN_SQ
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: the bodies are removed and destroyed before their system, and the system is
        // deleted before the layer objects, scratch memory and jobs it was given.
        unsafe {
            for id in self.added.drain(..) {
                JPC_BodyInterface_RemoveBody(self.bodies, id);
                JPC_BodyInterface_DestroyBody(self.bodies, id);
            }
            JPC_PhysicsSystem_delete(self.system);
            JPC_BroadPhaseLayerInterface_delete(self.broad_layers);
            JPC_ObjectVsBroadPhaseLayerFilter_delete(self.object_broad_filter);
            JPC_ObjectLayerPairFilter_delete(self.object_filter);
            JPC_JobSystemThreadPool_delete(self.jobs);
            JPC_TempAllocatorImpl_delete(self.scratch);
        }
    }
}

/// Frees an error string Jolt handed out, if any.
///
/// # Safety
/// `error` is null or a string from a failed Jolt `Create` call, not yet freed.
unsafe fn release_error(error: *mut JPC_String) {
    if !error.is_null() {
        // SAFETY: the caller's contract.
        unsafe { JPC_String_delete(error) };
    }
}

fn vector([x, y, z]: [f32; 3]) -> JPC_Vec3 {
    JPC_Vec3 { x, y, z, _w: z }
}

fn real_vector([x, y, z]: [f32; 3]) -> JPC_RVec3 {
    JPC_RVec3 { x, y, z, _w: z }
}

unsafe extern "C" fn broad_layer_count(_this: *const c_void) -> c_uint {
    BROAD_LAYERS
}

unsafe extern "C" fn broad_layer_of(
    _this: *const c_void,
    layer: JPC_ObjectLayer,
) -> JPC_BroadPhaseLayer {
    if layer == STILL_LAYER {
        STILL_BROAD_LAYER
    } else {
        MOVING_BROAD_LAYER
    }
}

const BROAD_LAYER_FNS: JPC_BroadPhaseLayerInterfaceFns = JPC_BroadPhaseLayerInterfaceFns {
    GetNumBroadPhaseLayers: Some(broad_layer_count),
    GetBroadPhaseLayer: Some(broad_layer_of),
};

/// Still slabs meet only moving dice; dice meet everything.
unsafe extern "C" fn object_meets_broad_layer(
    _this: *const c_void,
    layer: JPC_ObjectLayer,
    broad: JPC_BroadPhaseLayer,
) -> bool {
    layer == MOVING_LAYER || broad == MOVING_BROAD_LAYER
}

const OBJECT_BROAD_FNS: JPC_ObjectVsBroadPhaseLayerFilterFns =
    JPC_ObjectVsBroadPhaseLayerFilterFns {
        ShouldCollide: Some(object_meets_broad_layer),
    };

unsafe extern "C" fn objects_meet(
    _this: *const c_void,
    first: JPC_ObjectLayer,
    second: JPC_ObjectLayer,
) -> bool {
    first == MOVING_LAYER || second == MOVING_LAYER
}

const OBJECT_PAIR_FNS: JPC_ObjectLayerPairFilterFns = JPC_ObjectLayerPairFilterFns {
    ShouldCollide: Some(objects_meet),
};

#[cfg(test)]
mod cache_tests {
    use super::{JoltTumbler, cached_die_shape, cached_tray_shapes};
    use crate::throw::{DiceTumble, Launch};
    use crate::wire::DieKind;

    #[test]
    fn tray_and_die_shapes_are_cached_by_once_lock_and_safe_across_repeated_throws() {
        let tray_a = cached_tray_shapes();
        let tray_b = cached_tray_shapes();
        assert_eq!(tray_a, tray_b);
        assert!(tray_a.iter().all(|&addr| addr != 0));

        for kind in DieKind::ALL {
            let p1 = cached_die_shape(kind).expect("die shape builds");
            let p2 = cached_die_shape(kind).expect("die shape cached");
            assert_eq!(p1, p2, "shape pointer must be reused for {kind:?}");
            assert!(!p1.is_null());
        }

        let tumbler = JoltTumbler::new();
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
        assert_eq!(
            first.paths, second.paths,
            "cached shapes stay deterministic"
        );
    }
}
