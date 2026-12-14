use std::path::PathBuf;

use df_rig::{
    Conventions, Mat4, Rig, RigProfile, RiggedModel, StandardBone, StandardPose, Transform, Vec3,
};

use crate::body::BodyProportions;
use crate::foot_placement::{
    FEET_HANDOVER_S, FootPhase, FootPhases, FootPlacementConfig, FootPlacementEngine,
    FootPlacementFrame, FootPlacementReport, ankle_holds_of_poses, foot_phases_of_poses, knee_pole,
    slewed, sole_heights,
};
use crate::pacing::{GaitPacer, GaitPacerConfig};
use crate::synth::{AnimKind, LocomotionStyle, Posture, SynthRequest, synth_pose, synthesize};
use crate::terrain::{FlatSurface, RampSurface, StairSurface, TerrainSurface};

const DT_S: f32 = 1.0 / 60.0;

fn models() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

pub(crate) fn maren() -> (Rig, RigProfile) {
    let glb = std::fs::read(models().join("maren/maren-rigged.glb")).expect("Maren's rig");
    let rig = RiggedModel::from_glb(&glb).expect("the rig reads").rig;
    let table = std::fs::read(models().join("skeletons.json")).expect("the convention table");
    let conventions = Conventions::from_json(&table).expect("the table reads");
    let profile = RigProfile::new(&rig, conventions.get("mixamo").unwrap()).unwrap();
    (rig, profile)
}

fn standing() -> StandardPose {
    synth_pose(
        &SynthRequest::new(AnimKind::PostureBias(Posture::Standing)),
        0.0,
    )
}

fn placed_at(x: f32, y: f32, z: f32) -> Mat4 {
    Transform {
        translation: Vec3::new(x, y, z),
        ..Transform::IDENTITY
    }
    .matrix()
}

/// How far `knee` stands in front of the line from `hip` to `ankle`, along `front` (metres).
fn knee_ahead(hip: Vec3, knee: Vec3, ankle: Vec3, front: Vec3) -> f32 {
    let line = (ankle - hip).normalized().unwrap();
    let off = (knee - hip) - line * (knee - hip).dot(line);
    let front = (front - line * front.dot(line)).normalized().unwrap();
    off.dot(front)
}

struct Placed {
    report: FootPlacementReport,
    worlds: Vec<Mat4>,
}

fn run(
    engine: &mut FootPlacementEngine,
    rig: &Rig,
    profile: &RigProfile,
    pose: &StandardPose,
    placed: Mat4,
    terrain: &dyn TerrainSurface,
    phases: FootPhases,
) -> Placed {
    run_strides(engine, rig, profile, pose, placed, terrain, phases, 1.0)
}

#[allow(clippy::too_many_arguments, reason = "one frame's inputs")]
fn run_strides(
    engine: &mut FootPlacementEngine,
    rig: &Rig,
    profile: &RigProfile,
    pose: &StandardPose,
    placed: Mat4,
    terrain: &dyn TerrainSurface,
    phases: FootPhases,
    stride_scale: f32,
) -> Placed {
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let report = engine.solve(
        FootPlacementFrame {
            rig,
            profile,
            pose,
            figure_placed: placed,
            terrain,
            phases,
            dt_s: DT_S,
            stride_scale,
            off_feet: false,
        },
        &mut locals,
        &mut worlds,
    );
    Placed { report, worlds }
}

fn assert_knees_forward(profile: &RigProfile, placed: &Mat4, worlds: &[Mat4], context: &str) {
    let at = |bone| placed.transform_point(worlds[profile.node(bone).unwrap()].translation());
    let front = placed.transform_vector(profile.bone_front(StandardBone::Hips, worlds).unwrap());
    for (hip, knee, ankle) in [
        (
            StandardBone::LeftUpperLeg,
            StandardBone::LeftLowerLeg,
            StandardBone::LeftFoot,
        ),
        (
            StandardBone::RightUpperLeg,
            StandardBone::RightLowerLeg,
            StandardBone::RightFoot,
        ),
    ] {
        let ahead = knee_ahead(at(hip), at(knee), at(ankle), front);
        assert!(
            ahead > -1e-3,
            "{context}: {knee:?} bends {ahead} m backwards"
        );
    }
}

fn foot_front(profile: &RigProfile, placed: &Mat4, worlds: &[Mat4], foot: StandardBone) -> Vec3 {
    placed
        .transform_vector(profile.bone_front(foot, worlds).unwrap())
        .normalized()
        .unwrap()
}

#[test]
fn ramps_tilt_the_ankles_to_the_slope_and_drop_the_pelvis_to_the_lower_foot() {
    let (rig, profile) = maren();
    let pose = standing();
    for slope_deg in [15.0_f32, 25.0] {
        let slope = slope_deg.to_radians();
        let uphill = RampSurface {
            slope_rad: slope,
            yaw_rad: 0.0,
        };
        let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
        let placed = placed_at(0.0, 0.0, 0.0);
        let mut last = None;
        for _ in 0..40 {
            last = Some(run(
                &mut engine,
                &rig,
                &profile,
                &pose,
                placed,
                &uphill,
                FootPhases::STANDING,
            ));
        }
        let Placed { report, worlds } = last.unwrap();
        for (foot, side) in [
            (StandardBone::LeftFoot, report.left),
            (StandardBone::RightFoot, report.right),
        ] {
            assert!(
                (side.ankle_pitch_rad.to_degrees() - slope_deg).abs() < 0.5,
                "{slope_deg}: {foot:?} pitches {}",
                side.ankle_pitch_rad.to_degrees()
            );
            assert!(side.ankle_roll_rad.abs() < 1e-3);
            let normal = uphill.sample(0.0, 0.0).normal;
            let along = foot_front(&profile, &placed, &worlds, foot).dot(normal);
            assert!(
                along.abs() < 0.06,
                "{slope_deg}: {foot:?} sole is off the slope by {along}"
            );
            assert!(
                side.ik_error_m < 0.01,
                "{slope_deg}: {foot:?} misses by {}",
                side.ik_error_m
            );
            let ankle = placed.transform_point(worlds[profile.node(foot).unwrap()].translation());
            let above = ankle.y - uphill.sample(ankle.x, ankle.z).height_y_m;
            assert!(
                above > 0.02 && above < 0.2,
                "{slope_deg}: {foot:?} ankle {above} m up"
            );
        }
        assert_knees_forward(&profile, &placed, &worlds, "uphill ramp");

        // Across the slope the left foot stands higher: the pelvis drops to the right one.
        let across = RampSurface {
            slope_rad: slope,
            yaw_rad: std::f32::consts::FRAC_PI_2,
        };
        let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
        let mut last = None;
        for _ in 0..40 {
            last = Some(run(
                &mut engine,
                &rig,
                &profile,
                &pose,
                placed,
                &across,
                FootPhases::STANDING,
            ));
        }
        let Placed { report, worlds } = last.unwrap();
        let right_ankle = report.right.target_ankle;
        let drop = report.pelvis_offset_m;
        assert!(drop < -0.01, "{slope_deg}: the pelvis drops only {drop} m");
        assert!(right_ankle.y < report.left.target_ankle.y);
        let roll_goal = slope_deg.min(18.0);
        for side in [report.left, report.right] {
            assert!(
                (side.ankle_roll_rad.to_degrees() - roll_goal).abs() < 0.5,
                "{slope_deg}: rolls {} not {roll_goal}",
                side.ankle_roll_rad.to_degrees()
            );
            assert!(side.ik_error_m < 0.01);
        }
        assert_knees_forward(&profile, &placed, &worlds, "across the ramp");
    }
}

#[test]
fn stairs_drop_the_pelvis_lock_the_planted_feet_and_keep_knees_forward() {
    let (rig, profile) = maren();
    let pose = standing();
    // The riser runs along z through the origin; the left foot (+x) stands on the first step.
    let stairs = StairSurface {
        step_height_m: 0.2,
        tread_depth_m: 0.3,
        yaw_rad: std::f32::consts::FRAC_PI_2,
        step_count: 4,
    };
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let mut placed = placed_at(0.0, 0.2, 0.0);
    let mut last = None;
    for _ in 0..40 {
        last = Some(run(
            &mut engine,
            &rig,
            &profile,
            &pose,
            placed,
            &stairs,
            FootPhases::STANDING,
        ));
    }
    let Placed { report, worlds } = last.unwrap();
    assert!(
        (report.pelvis_offset_m + 0.2).abs() < 0.03,
        "the pelvis drops {} m for a 0.2 m step",
        report.pelvis_offset_m
    );
    assert!((report.left.ground.height_y_m - 0.2).abs() < 1e-4);
    assert!(report.right.ground.height_y_m.abs() < 1e-4);
    for side in [report.left, report.right] {
        assert!(side.planted);
        assert!(
            side.ik_error_m < 0.01,
            "a foot misses its tread by {}",
            side.ik_error_m
        );
    }
    assert_knees_forward(&profile, &placed, &worlds, "standing on a step");

    // The figure drifts along the riser while both feet stay planted: they must not skate.
    let ankles = |worlds: &[Mat4], placed: &Mat4| {
        [StandardBone::LeftFoot, StandardBone::RightFoot]
            .map(|foot| placed.transform_point(worlds[profile.node(foot).unwrap()].translation()))
    };
    let start = ankles(&worlds, &placed);
    for frame in 1..=10 {
        placed = placed_at(0.0, 0.2, 0.01 * frame as f32);
        let Placed { worlds, .. } = run(
            &mut engine,
            &rig,
            &profile,
            &pose,
            placed,
            &stairs,
            FootPhases::STANDING,
        );
        for (now, then) in ankles(&worlds, &placed).iter().zip(start) {
            let skate = Vec3::new(now.x - then.x, 0.0, now.z - then.z).length();
            assert!(
                skate < 0.01,
                "a planted foot skates {skate} m at frame {frame}"
            );
        }
        assert_knees_forward(&profile, &placed, &worlds, "drifting on a step");
    }
}

#[test]
fn swinging_feet_clear_stair_risers_while_walking_up() {
    let (rig, profile) = maren();
    let mut request = SynthRequest::new(AnimKind::Locomotion(LocomotionStyle::Walk));
    request.fps = 60.0;
    let walk = synthesize(&request).unwrap();
    let speed_m_s = walk.clip.planted_speed_hip_heights_per_s().unwrap() * profile.hip_height_m();
    let stairs = StairSurface {
        step_height_m: 0.2,
        tread_depth_m: 0.3,
        yaw_rad: 0.0,
        step_count: 6,
    };
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let frames = walk.foot_phases.len();
    let mut planted_on_step = false;
    // Paced as a climber walks: slower up the stairs and never ahead of its footholds.
    let mut pacer = GaitPacer::new(speed_m_s, GaitPacerConfig::default());
    let (mut root_z, mut clip_s, mut lag_m) = (-0.45_f32, 0.0_f32, 0.0_f32);
    for frame in 0..(frames * 3) {
        let front = Vec3::new(0.0, 0.0, 1.0);
        let grade = pacer.grade_ahead(
            &stairs,
            Vec3::new(0.0, 0.0, root_z),
            front,
            profile.hip_height_m(),
        );
        let pace = pacer.advance(grade, lag_m, DT_S);
        root_z += pace.speed_m_s * DT_S;
        clip_s += pace.playback_rate * DT_S;
        let cycle = (clip_s / DT_S).round() as usize % (frames - 1);
        let pose = walk.clip.sample(clip_s, true);
        // The game stands the root on the ground averaged over a tread, so it climbs smoothly.
        let root_y = (-3..=3)
            .map(|step| stairs.sample(0.0, root_z + step as f32 * 0.05).height_y_m)
            .sum::<f32>()
            / 7.0;
        let placed = placed_at(0.0, root_y, root_z);
        let Placed { report, worlds } = run_strides(
            &mut engine,
            &rig,
            &profile,
            &pose,
            placed,
            &stairs,
            walk.foot_phases[cycle],
            pace.stride_scale,
        );
        lag_m = report.foothold_lag_m;
        for bone in [
            StandardBone::LeftFoot,
            StandardBone::LeftToes,
            StandardBone::RightFoot,
            StandardBone::RightToes,
        ] {
            let at = placed.transform_point(worlds[profile.node(bone).unwrap()].translation());
            let ground = stairs.sample(at.x, at.z).height_y_m;
            assert!(
                at.y > ground - 0.012,
                "frame {frame}: {bone:?} at {} clips into a {ground} m tread",
                at.y
            );
        }
        for side in [report.left, report.right] {
            if side.planted && side.ground.height_y_m > 0.19 {
                planted_on_step = true;
            }
        }
        assert_knees_forward(&profile, &placed, &worlds, "walking up stairs");
    }
    assert!(planted_on_step, "no foot ever lands on a step");
}

#[test]
fn phases_read_from_a_walk_match_the_gait_that_made_it() {
    let walk = synthesize(&SynthRequest::new(AnimKind::Locomotion(
        LocomotionStyle::Walk,
    )))
    .expect("the walk synthesizes");
    let frame_s = walk.clip.frame_s();
    let poses: Vec<StandardPose> = (0..walk.foot_phases.len())
        .map(|frame| walk.clip.sample(frame as f32 * frame_s, true))
        .collect();
    let speed_m_s = walk
        .clip
        .planted_speed_hip_heights_per_s()
        .map(|speed| speed * 0.95);
    let read = foot_phases_of_poses(
        &poses,
        &BodyProportions::standard(0.95),
        frame_s,
        speed_m_s,
        true,
    );
    let agree = |side: fn(&FootPhases) -> bool| {
        read.iter()
            .zip(&walk.foot_phases)
            .filter(|(read, made)| side(read) == side(made))
            .count() as f32
            / read.len() as f32
    };
    let left = agree(|phases| phases.left.is_stance());
    let right = agree(|phases| phases.right.is_stance());
    assert!(
        left > 0.8 && right > 0.8,
        "planted frames agree {left} left, {right} right"
    );
}

#[test]
fn the_ground_holds_an_ankle_for_the_part_of_its_stance_it_does_not_roll_through() {
    let walk = synthesize(&SynthRequest::new(AnimKind::Locomotion(
        LocomotionStyle::Walk,
    )))
    .expect("the walk synthesizes");
    let frame_s = walk.clip.frame_s();
    let poses: Vec<StandardPose> = (0..walk.foot_phases.len())
        .map(|frame| walk.clip.sample(frame as f32 * frame_s, true))
        .collect();
    let speed = walk.clip.planted_speed_hip_heights_per_s();
    let speed_m_s = speed.expect("the walk's planted speed") * 0.95;
    let body = BodyProportions::standard(0.95);
    let held = ankle_holds_of_poses(&poses, &body, frame_s, speed_m_s);
    // Never outside the stance the gait gave the foot, and for most of that stance (the rest
    // is the foot coming down and the heel rolling up onto its toes).
    for (named, side) in [
        (
            "left",
            (|phases| phases.left.is_stance()) as fn(&FootPhases) -> bool,
        ),
        ("right", |phases| phases.right.is_stance()),
    ] {
        let frames = |wanted: fn(bool, bool) -> bool| {
            let pairs = held.iter().zip(&walk.foot_phases);
            pairs
                .filter(|(held, made)| wanted(side(held), side(made)))
                .count()
        };
        let (held, stood) = (frames(|held, _| held), frames(|_, made| made));
        let both = frames(|held, made| held && made);
        assert_eq!(both, held, "the {named} ankle is held outside its stance");
        assert!(
            both < stood && both as f32 > 0.6 * stood as f32,
            "the {named} ankle is held {both} of its stance's {stood} frames"
        );
    }
}

#[test]
fn an_imported_walk_plants_each_foot_in_turn_and_never_flies() {
    let json = std::fs::read(models().join("clips/walk.clip.json")).expect("the walk clip");
    let clip = df_rig::StandardClip::from_json(&json).expect("the clip reads");
    let frames = (clip.duration_s() / clip.frame_s()).round() as usize + 1;
    let poses: Vec<StandardPose> = (0..frames)
        .map(|frame| clip.sample(frame as f32 * clip.frame_s(), true))
        .collect();
    let speed_m_s = clip
        .planted_speed_hip_heights_per_s()
        .map(|speed| speed * 0.95);
    let phases = foot_phases_of_poses(
        &poses,
        &BodyProportions::standard(0.95),
        clip.frame_s(),
        speed_m_s,
        true,
    );
    assert_eq!(phases.len(), frames);
    assert_eq!(
        phases[0],
        phases[frames - 1],
        "the loop's seam frames differ"
    );
    for (frame, phases) in phases.iter().enumerate() {
        assert!(
            phases.left.is_stance() || phases.right.is_stance(),
            "frame {frame}: both feet in the air"
        );
    }
    for (side, swings) in [
        (
            "left",
            phases.iter().filter(|p| !p.left.is_stance()).count(),
        ),
        (
            "right",
            phases.iter().filter(|p| !p.right.is_stance()).count(),
        ),
    ] {
        assert!(
            swings > frames / 5,
            "the {side} foot only swings {swings} of {frames} frames"
        );
    }
}

#[test]
fn imported_walks_and_runs_keep_planted_feet_still_on_flat_ground_and_slopes() {
    let (rig, profile) = maren();
    let hip_height_m = profile.hip_height_m();
    let flat = RampSurface {
        slope_rad: 0.0,
        yaw_rad: 0.0,
    };
    let ramp = RampSurface {
        slope_rad: 15.0_f32.to_radians(),
        yaw_rad: 0.0,
    };
    for clip_id in ["walk", "run"] {
        let json =
            std::fs::read(models().join(format!("clips/{clip_id}.clip.json"))).expect("the clip");
        let clip = df_rig::StandardClip::from_json(&json).expect("the clip reads");
        let speed_m_s = clip.planted_speed_hip_heights_per_s().expect("it walks") * hip_height_m;
        let frame_s = clip.frame_s();
        let cycle = (clip.duration_s() / frame_s).round() as usize;
        let cycle_poses: Vec<StandardPose> = (0..=cycle)
            .map(|frame| clip.sample(frame as f32 * frame_s, true))
            .collect();
        let phases = foot_phases_of_poses(
            &cycle_poses,
            &BodyProportions::standard(hip_height_m),
            frame_s,
            Some(speed_m_s),
            true,
        );
        for (ground, terrain) in [("flat", &flat), ("15 degree ramp", &ramp)] {
            let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
            let (mut locals, mut worlds) = (Vec::new(), Vec::new());
            let mut was: Option<[(bool, Vec3); 2]> = None;
            for frame in 0..cycle * 3 {
                let z = -0.6 + speed_m_s * frame as f32 * frame_s;
                let placed = placed_at(0.0, terrain.sample(0.0, z).height_y_m, z);
                let report = engine.solve(
                    FootPlacementFrame {
                        rig: &rig,
                        profile: &profile,
                        pose: &cycle_poses[frame % cycle],
                        figure_placed: placed,
                        terrain,
                        phases: phases[frame % cycle],
                        dt_s: frame_s,
                        stride_scale: 1.0,
                        off_feet: false,
                    },
                    &mut locals,
                    &mut worlds,
                );
                let ankle = |foot| {
                    placed.transform_point(worlds[profile.node(foot).unwrap()].translation())
                };
                let now = [
                    (report.left.planted, ankle(StandardBone::LeftFoot)),
                    (report.right.planted, ankle(StandardBone::RightFoot)),
                ];
                if let Some(was) = was {
                    for ((planted_then, then), (planted_now, at)) in was.into_iter().zip(now) {
                        if planted_then && planted_now {
                            let slide = Vec3::new(at.x - then.x, 0.0, at.z - then.z).length();
                            assert!(
                                slide < 0.01,
                                "{clip_id} on {ground}: a planted foot slides {slide} m at frame \
                                 {frame}"
                            );
                        }
                    }
                }
                was = Some(now);
            }
        }
    }
}

/// How an imported locomotion clip fares walked across `terrain` through the engine.
#[derive(Debug, Default)]
struct TerrainWalk {
    /// The most a planted ankle moved between frames (metres).
    most_slide_m: f32,
    /// The lowest a toe joint stood above the ground under it (negative: inside it).
    least_toe_clearance_m: f32,
    /// The lowest the hips stood above the ground under them, in standing hip heights.
    least_hip_share: f32,
    /// Frames walked.
    frames: usize,
    /// The slowest the pacer went, as a share of level speed.
    least_speed_share: f32,
    /// The most either knee folded, in degrees (0 straight).
    most_knee_fold_deg: f32,
    /// Where it folded most: frame, ankle z, and whether each foot was planted.
    most_knee_fold_at: (usize, f32, bool, bool),
    /// The trunk's most forward and most backward lean, in radians.
    most_lean_rad: f32,
    least_lean_rad: f32,
}

/// Walks `clip_id` over `terrain` up to `end_z`, from far enough back to brake for it.
fn walk_clip_over(clip_id: &str, terrain: &dyn TerrainSurface, end_z: f32) -> TerrainWalk {
    let (rig, profile) = maren();
    let hip_height_m = profile.hip_height_m();
    let json =
        std::fs::read(models().join(format!("clips/{clip_id}.clip.json"))).expect("the clip");
    let clip = df_rig::StandardClip::from_json(&json).expect("the clip reads");
    let speed_m_s = clip.planted_speed_hip_heights_per_s().expect("it walks") * hip_height_m;
    let frame_s = clip.frame_s();
    let braking_m = speed_m_s * speed_m_s / (2.0 * GaitPacerConfig::default().deceleration_m_s2);
    let start_z = -(braking_m + 0.5).max(0.6);
    let cycle = (clip.duration_s() / frame_s).round() as usize;
    let poses: Vec<StandardPose> = (0..=cycle)
        .map(|frame| clip.sample(frame as f32 * frame_s, true))
        .collect();
    let phases = foot_phases_of_poses(
        &poses,
        &BodyProportions::standard(hip_height_m),
        frame_s,
        Some(speed_m_s),
        true,
    );
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let mut walk = TerrainWalk {
        least_toe_clearance_m: f32::MAX,
        least_hip_share: f32::MAX,
        least_speed_share: f32::MAX,
        most_lean_rad: f32::MIN,
        least_lean_rad: f32::MAX,
        ..TerrainWalk::default()
    };
    let mut was: Option<[(bool, Vec3); 2]> = None;
    let mut pacer = GaitPacer::new(speed_m_s, GaitPacerConfig::default());
    let mut lag_m = 0.0;
    let (mut z, mut clip_s) = (start_z, 0.0_f32);
    let mut frame = 0;
    while z < end_z && frame < 2000 {
        let grade = pacer.grade_ahead(
            terrain,
            Vec3::new(0.0, 0.0, z),
            Vec3::new(0.0, 0.0, 1.0),
            hip_height_m,
        );
        let pace = pacer.advance(grade, lag_m, frame_s);
        let cycle_frame = (clip_s / frame_s).round() as usize % cycle;
        walk.least_speed_share = walk.least_speed_share.min(pace.speed_m_s / speed_m_s);
        // The root climbs with the ground averaged over a stride, as the preview walks it.
        let root_y = (-3..=3)
            .map(|step| terrain.sample(0.0, z + step as f32 * 0.32 / 6.0).height_y_m)
            .sum::<f32>()
            / 7.0;
        let placed = placed_at(0.0, root_y, z);
        let report = engine.solve(
            FootPlacementFrame {
                rig: &rig,
                profile: &profile,
                pose: &clip.sample(clip_s, true),
                figure_placed: placed,
                terrain,
                phases: phases[cycle_frame],
                dt_s: frame_s,
                stride_scale: pace.stride_scale,
                off_feet: false,
            },
            &mut locals,
            &mut worlds,
        );
        lag_m = report.foothold_lag_m;
        let at = |bone| placed.transform_point(worlds[profile.node(bone).unwrap()].translation());
        let ground = |point: Vec3| terrain.sample(point.x, point.z).height_y_m;
        let now = [
            (report.left.planted, at(StandardBone::LeftFoot)),
            (report.right.planted, at(StandardBone::RightFoot)),
        ];
        for toes in [StandardBone::LeftToes, StandardBone::RightToes] {
            let toe = at(toes);
            walk.least_toe_clearance_m = walk.least_toe_clearance_m.min(toe.y - ground(toe));
        }
        walk.most_lean_rad = walk.most_lean_rad.max(report.trunk_lean_rad);
        walk.least_lean_rad = walk.least_lean_rad.min(report.trunk_lean_rad);
        let hips = at(StandardBone::Hips);
        walk.least_hip_share = walk
            .least_hip_share
            .min((hips.y - ground(hips)) / hip_height_m);
        for (hip, knee, ankle) in [
            (
                StandardBone::LeftUpperLeg,
                StandardBone::LeftLowerLeg,
                StandardBone::LeftFoot,
            ),
            (
                StandardBone::RightUpperLeg,
                StandardBone::RightLowerLeg,
                StandardBone::RightFoot,
            ),
        ] {
            let thigh = (at(knee) - at(hip)).normalized().unwrap();
            let shin = (at(ankle) - at(knee)).normalized().unwrap();
            let fold = thigh.dot(shin).clamp(-1.0, 1.0).acos().to_degrees();
            if fold > walk.most_knee_fold_deg {
                walk.most_knee_fold_deg = fold;
                walk.most_knee_fold_at = (
                    frame,
                    at(ankle).z,
                    report.left.planted,
                    report.right.planted,
                );
            }
        }
        if let Some(was) = was {
            for ((planted_then, then), (planted_now, ankle)) in was.into_iter().zip(now) {
                if planted_then && planted_now {
                    let slide = Vec3::new(ankle.x - then.x, 0.0, ankle.z - then.z).length();
                    walk.most_slide_m = walk.most_slide_m.max(slide);
                }
            }
        }
        was = Some(now);
        walk.frames += 1;
        frame += 1;
        z += pace.speed_m_s * frame_s;
        clip_s += pace.playback_rate * frame_s;
    }
    walk
}

/// Clips with the foot planner climb ramps; stairs are taken by the procedural gait (see
/// `procedural_gait_tests`).
#[test]
fn imported_gaits_climb_ramps_paced_balanced_and_on_level_footholds() {
    let ramp = RampSurface {
        slope_rad: 25.0_f32.to_radians(),
        yaw_rad: 0.0,
    };
    let flat = RampSurface {
        slope_rad: 0.0,
        yaw_rad: 0.0,
    };
    let grounds: [(&str, &dyn TerrainSurface); 2] =
        [("a 25 degree ramp", &ramp), ("flat ground", &flat)];
    for clip in ["walk", "run", "sneaky_walk", "agile_sprint"] {
        let level_fold_deg = walk_clip_over(clip, &flat, 2.4).most_knee_fold_deg;
        for (ground, terrain) in grounds {
            let walk = walk_clip_over(clip, terrain, 2.4);
            let context = format!("{clip} on {ground}: {walk:?}");
            assert!(walk.most_slide_m < 0.01, "a planted foot slides: {context}");
            assert!(
                walk.least_toe_clearance_m > 0.0,
                "a toe sinks into the ground: {context}"
            );
            // Up to a riser's height may stand between the hips and the ground right under
            // them; past that the body must not crouch.
            assert!(walk.least_hip_share > 0.5, "the hips sink: {context}");
            // A knee folds deeper to lift a foot onto a step, never into a squat.
            assert!(
                walk.most_knee_fold_deg < level_fold_deg + 45.0,
                "a knee folds too far ({level_fold_deg} on the level): {context}"
            );
            if ground == "flat ground" {
                assert!(
                    walk.least_speed_share > 0.99,
                    "slowed on the level: {context}"
                );
                assert!(
                    walk.most_lean_rad.abs() < 0.01 && walk.least_lean_rad.abs() < 0.01,
                    "leans on the level: {context}"
                );
            } else {
                assert!(
                    walk.least_speed_share < 0.75,
                    "climbs at level speed: {context}"
                );
                assert!(
                    walk.most_lean_rad > 10.0_f32.to_radians(),
                    "does not lean into the climb: {context}"
                );
                assert!(
                    walk.least_lean_rad > -0.01,
                    "leans back climbing: {context}"
                );
            }
        }
    }
}

#[test]
fn a_leaning_climber_keeps_its_arms_hanging_as_animated() {
    let (rig, profile) = maren();
    let stairs = StairSurface {
        step_height_m: 0.2,
        tread_depth_m: 0.32,
        yaw_rad: 0.0,
        step_count: 6,
    };
    let flat = RampSurface {
        slope_rad: 0.0,
        yaw_rad: 0.0,
    };
    let pose = standing();
    // Each forearm's direction in the world, standing on the stairs' second tread and on flat
    // ground: the trunk leans on the stairs, the arms must not.
    let forearms = |terrain: &dyn TerrainSurface, y: f32| {
        let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
        let placed = placed_at(0.0, y, 0.5);
        let mut lean = 0.0;
        let mut worlds = Vec::new();
        for _ in 0..120 {
            let solved = run(
                &mut engine,
                &rig,
                &profile,
                &pose,
                placed,
                terrain,
                FootPhases::STANDING,
            );
            lean = solved.report.trunk_lean_rad;
            worlds = solved.worlds;
        }
        let at = |bone| placed.transform_point(worlds[profile.node(bone).unwrap()].translation());
        let arms = [
            (StandardBone::LeftLowerArm, StandardBone::LeftHand),
            (StandardBone::RightLowerArm, StandardBone::RightHand),
        ]
        .map(|(elbow, hand)| (at(hand) - at(elbow)).normalized().unwrap());
        (lean, arms)
    };
    let (climb_lean, climbing) = forearms(&stairs, 0.4);
    let (level_lean, level) = forearms(&flat, 0.0);
    assert!(
        climb_lean > 10.0_f32.to_radians(),
        "no lean on the stairs: {climb_lean}"
    );
    assert!(level_lean.abs() < 0.01, "leans on the level: {level_lean}");
    for (climbing, level) in climbing.into_iter().zip(level) {
        let turned = climbing.dot(level).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            turned < 5.0,
            "a forearm turned {turned} degrees with the lean"
        );
    }
}

/// A knee keeps its side of its leg as the trunk bows: the hips' front swings down onto the
/// line from the hip to the ankle and past it, where it would put the knee behind the leg,
/// and the pose's own knee says which way the leg bends instead; and a pole that jumps is
/// followed no faster than a knee's plane may turn.
#[test]
fn a_knee_keeps_its_side_as_a_deep_bow_brings_the_hips_front_onto_the_leg() {
    let hip = Vec3::new(0.0, 1.0, 0.0);
    let knee = Vec3::new(0.0, 0.6, 0.25);
    let ankle = Vec3::new(0.0, 0.1, 0.1);
    let line = (ankle - hip).normalized().unwrap();
    let frame_s = 1.0 / 30.0;
    let mut held: Option<Vec3> = None;
    for step in 0..=70 {
        let pitch = (step as f32 * 2.0).to_radians();
        let front = Vec3::new(0.0, -pitch.sin(), pitch.cos());
        let pole = knee_pole(front, hip, knee, ankle, ankle);
        let ahead = (pole - line * pole.dot(line)).z;
        assert!(
            ahead > 0.05,
            "bowed {} degrees the knee's pole is {ahead} ahead",
            step * 2
        );
        // An upright trunk's front is the pole as it was.
        if step == 0 {
            assert_eq!(pole, front);
        }
        let followed = slewed(held, pole, frame_s);
        if let Some(held) = held {
            let turned = held
                .normalized()
                .unwrap()
                .dot(followed.normalized().unwrap());
            assert!(turned.clamp(-1.0, 1.0).acos().to_degrees() <= 24.01);
        }
        held = Some(followed);
    }

    // A straight leg has no knee to ask: the hips' front stays the pole.
    let down = Vec3::new(0.0, -1.0, 0.0);
    let straight = knee_pole(down, hip, hip + (ankle - hip) * 0.5, ankle, ankle);
    assert_eq!(straight, down);

    // A foot lifted onto a step ahead keeps the pole of an upright trunk: its front.
    let front = Vec3::new(0.0, 0.0, 1.0);
    let lifted = knee_pole(front, hip, knee, ankle, Vec3::new(0.0, 0.45, 0.4));
    assert_eq!(lifted, front);

    // A pole thrown across to the other side is followed 24 degrees a frame.
    let thrown = slewed(
        Some(Vec3::new(0.0, 0.0, 1.0)),
        Vec3::new(1.0, 0.0, 0.0),
        frame_s,
    );
    let turned = thrown.dot(Vec3::new(0.0, 0.0, 1.0)).acos().to_degrees();
    assert!((turned - 24.0).abs() < 0.01, "{turned}");
    assert!(thrown.x > 0.0);
}

/// A swing that begins again while the foot is in the air (a move starts as a foot steps)
/// goes on from where the foot is: the foot does not jump back to where it was last planted.
#[test]
fn a_swing_begun_again_in_the_air_goes_on_from_where_the_foot_is() {
    let (rig, profile) = maren();
    let floor = FlatSurface { height_y_m: 0.0 };
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let pose = standing();
    let planted = FootPhases {
        left: FootPhase::Stance { progress: 0.5 },
        right: FootPhase::Stance { progress: 0.5 },
    };
    let swinging = |progress: f32| FootPhases {
        left: FootPhase::Swing { progress },
        ..planted
    };
    // The figure stands, then is carried 0.2 m ahead of its planted feet.
    let stand = |engine: &mut FootPlacementEngine, z: f32, phases: FootPhases| {
        run(
            engine,
            &rig,
            &profile,
            &pose,
            placed_at(0.0, 0.0, z),
            &floor,
            phases,
        )
        .report
        .left
        .target_ankle
    };
    let mut ankle = Vec3::ZERO;
    for _ in 0..30 {
        ankle = stand(&mut engine, 0.0, planted);
    }
    let behind = stand(&mut engine, 0.2, planted);
    assert!((behind.z - ankle.z).abs() < 1e-4, "the planted foot stays");
    // Its left foot swings most of the way to where the animation has it.
    let mut swung = behind;
    for step in 0..=8 {
        swung = stand(&mut engine, 0.2, swinging(step as f32 / 10.0));
    }
    assert!(swung.z - behind.z > 0.15, "the swing came {swung:?}");
    // The swing begins again: the foot is where it was, and goes on to the animation's place.
    let again = stand(&mut engine, 0.2, swinging(0.0));
    let moved = Vec3::new(again.x - swung.x, 0.0, again.z - swung.z).length();
    assert!(
        moved < 0.01,
        "the foot jumps {moved} m as its swing begins again"
    );
    assert!(
        (again.y - swung.y).abs() < 0.01,
        "{} to {}",
        swung.y,
        again.y
    );
    let mut landed = again;
    for step in 1..=10 {
        let next = stand(&mut engine, 0.2, swinging(step as f32 / 10.0));
        let stepped = (next - landed).length();
        assert!(stepped < 0.03, "the foot moves {stepped} m in a frame");
        landed = next;
    }
    assert!((landed.z - (behind.z + 0.2)).abs() < 0.005, "{landed:?}");
}

/// A body that gets up comes down onto the ground, never through it: while the engine takes
/// its feet up again, a foot the animation carries under the ground is held at the ground.
#[test]
fn a_body_taken_up_again_stands_on_the_ground_not_under_it() {
    let (rig, profile) = maren();
    let floor = FlatSurface { height_y_m: 0.0 };
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let (ankle_rest, toe_rest) = sole_heights(&rig, &profile).expect("the rig has feet");
    // The animation stands the body 0.08 hip heights too low: its feet are under the floor.
    let mut sunk = standing();
    sunk.set_hips_travel(sunk.hips_travel() + Vec3::new(0.0, -0.08, 0.0));
    let phases = FootPhases {
        left: FootPhase::Stance { progress: 0.5 },
        right: FootPhase::Stance { progress: 0.5 },
    };
    let feet = [
        (StandardBone::LeftFoot, ankle_rest),
        (StandardBone::RightFoot, ankle_rest),
        (StandardBone::LeftToes, toe_rest),
        (StandardBone::RightToes, toe_rest),
    ];
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    let mut lowest = |engine: &mut FootPlacementEngine, off_feet: bool| {
        engine.solve(
            FootPlacementFrame {
                rig: &rig,
                profile: &profile,
                pose: &sunk,
                figure_placed: placed_at(0.0, 0.0, 0.0),
                terrain: &floor,
                phases,
                dt_s: DT_S,
                stride_scale: 1.0,
                off_feet,
            },
            &mut locals,
            &mut worlds,
        );
        feet.iter()
            .filter_map(|(bone, rest)| Some(worlds[profile.node(*bone)?].translation().y - rest))
            .fold(f32::INFINITY, f32::min)
    };
    // Off its feet, the body is as animated.
    let mut let_go = 0.0;
    for _ in 0..(2.0 * FEET_HANDOVER_S / DT_S) as usize {
        let_go = lowest(&mut engine, true);
    }
    assert!(
        let_go < -0.05,
        "the animation's feet are {let_go} m over the floor"
    );
    // Back on them, no foot is under the floor from the first frame on.
    for frame in 0..(2.0 * FEET_HANDOVER_S / DT_S) as usize {
        let over = lowest(&mut engine, false);
        assert!(
            over > -0.001,
            "frame {frame}: a foot is {over} m over the floor"
        );
    }
}
