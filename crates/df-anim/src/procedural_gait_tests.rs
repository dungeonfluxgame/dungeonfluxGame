use std::path::PathBuf;

use df_rig::{
    Conventions, Rig, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose, Vec3,
    enforce_humanoid_limits,
};
use serde_json::Value;

use crate::foot_placement::FootPhase;
use crate::synth::{GaitCycle, PaceCue, PaceLevel, PacePlan, ProceduralGait, ProceduralGaitSpec};
use crate::terrain::{FlatSurface, RampSurface, StairSurface, TerrainSurface};

/// A figure's hip height as a share of its height (the preview's sizing).
const HIP_SHARE_OF_HEIGHT: f32 = 0.53;
/// How tall the standard figure stands, in metres: the one the human staircase is built for.
const STANDARD_HEIGHT_M: f32 = 1.75;
/// The frame rate the walks are checked at.
const FPS: f32 = 60.0;

fn models() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

/// Every battle figure: its id, rig and standing height (from the models manifest and the
/// heights table).
pub(crate) fn figures() -> Vec<(String, Rig, RigProfile, f32)> {
    let read = |path: PathBuf| -> Value {
        serde_json::from_slice(&std::fs::read(&path).expect("the file reads")).expect("JSON")
    };
    let manifest = read(models().join("manifest.json"));
    let heights = read(models().join("../data/heights.json"));
    let table = std::fs::read(models().join("skeletons.json")).expect("the convention table");
    let conventions = Conventions::from_json(&table).expect("the table reads");
    let characters = manifest["characters"].as_object().expect("characters");
    characters
        .iter()
        .map(|(id, entry)| {
            let glb = std::fs::read(models().join(entry["model"].as_str().unwrap())).unwrap();
            let rig = RiggedModel::from_glb(&glb).expect("the rig reads").rig;
            let convention = conventions
                .get(entry["convention"].as_str().unwrap())
                .unwrap();
            let profile = RigProfile::new(&rig, convention).unwrap();
            // A creature with no species listed stands as tall as its size.
            let size = entry["size"].as_str().unwrap();
            let height = entry["species"]
                .as_str()
                .and_then(|species| heights["species"][species][size]["height_m"].as_f64())
                .or_else(|| heights["sizes"][size].as_f64())
                .expect("a height") as f32;
            (id.clone(), rig, profile, height)
        })
        .collect()
}

/// One cycle of the imported gait `clip_id` at 30 frames a second, with the foot phases read
/// from its motion, for a figure `hip_height_m` tall at the hips.
fn cycle(clip_id: &str, hip_height_m: f32) -> GaitCycle {
    let json = std::fs::read(models().join(format!("clips/{clip_id}.clip.json"))).expect("a clip");
    let clip = StandardClip::from_json(&json).expect("the clip reads");
    GaitCycle::of_clip(&clip, hip_height_m).expect("a gait has a planted speed")
}

/// What a walk over some ground did, frame by frame.
#[derive(Debug, Default)]
struct Walked {
    /// The most a planted toe moved between frames (metres).
    most_slide_m: f32,
    /// Landings whose sole (the ankle to past the toes; from the ball of the foot on for a
    /// sole longer than the stairs' tread) stood on ground that was not one plane, and the
    /// ground under each landing.
    on_edge_landings: usize,
    landing_grounds_m: Vec<f32>,
    /// The lowest a toe or ankle joint stood above the ground under it, less its standing
    /// height (negative: sunk into the ground).
    least_clearance_m: f32,
    /// The lowest and highest the hips stood above the lower foot's ground, in standing hip
    /// heights.
    least_hip_share: f32,
    most_hip_share: f32,
    /// The longest a swinging leg stayed at its full reach (a foot the leg cannot follow), in
    /// seconds.
    longest_straight_swing_s: f32,
    /// The highest an ankle got over the hips (negative: always below them), in metres.
    most_ankle_over_hips_m: f32,
    /// The straightest and most bent a knee got (degrees from straight), and the most it
    /// changed in one frame.
    least_knee_deg: f32,
    most_knee_deg: f32,
    most_knee_step_deg: f32,
    /// Times a bent knee was straight for a thirtieth of a second and bent again (a leg locked
    /// at its reach as the hips ran from its foot).
    knee_flicks: usize,
    /// The most the hips' speed along the way and their height's speed changed, in m/s^2.
    most_forward_accel_m_s2: f32,
    most_vertical_accel_m_s2: f32,
    /// Where the hips ended up, and how long the walk took.
    end_hips: Vec3,
    duration_s: f32,
}

#[allow(clippy::too_many_arguments, reason = "one walk's inputs")]
fn walk_over(
    rig: &Rig,
    profile: &RigProfile,
    height_m: f32,
    clip_id: &str,
    terrain: &dyn TerrainSurface,
    tread_m: Option<f32>,
    start_z_m: f32,
    distance_m: f32,
) -> Walked {
    let hip_height_m = height_m * HIP_SHARE_OF_HEIGHT;
    let gait = ProceduralGait::plan(
        rig,
        profile,
        ProceduralGaitSpec {
            start_xz: [0.0, start_z_m],
            heading_rad: 0.0,
            distance_m,
            hip_height_m,
        },
        &cycle(clip_id, hip_height_m),
        terrain,
    )
    .expect("the rig has legs and the clip steps");
    measured(rig, profile, hip_height_m, &gait, terrain, tread_m)
}

/// How long the sole is that a landing is checked over, from the ankle on: the rest pose's
/// ankle-to-toe-joint length and half as much again past the toes, at the figure's size.
fn sole_m(rig: &Rig, profile: &RigProfile, hip_height_m: f32) -> f32 {
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    profile.pose_locals(rig, &StandardPose::REST, &mut locals);
    rig.world_matrices(&locals, &mut worlds);
    let rest = |bone| worlds[profile.node(bone).unwrap()].translation();
    let foot = rest(StandardBone::LeftToes) - rest(StandardBone::LeftFoot);
    1.5 * Vec3::new(foot.x, 0.0, foot.z).length() * hip_height_m / profile.hip_height_m()
}

/// What `gait` does, frame by frame, over `terrain` (stairs with treads `tread_m` deep, if
/// stairs: a sole longer than a tread is checked by the oversize-foot rule, see
/// [`every_figure_walks_and_runs_over_every_floor_on_planned_footsteps`]).
fn measured(
    rig: &Rig,
    profile: &RigProfile,
    hip_height_m: f32,
    gait: &ProceduralGait,
    terrain: &dyn TerrainSurface,
    tread_m: Option<f32>,
) -> Walked {
    let overhangs = tread_m.is_some_and(|tread_m| sole_m(rig, profile, hip_height_m) > tread_m);
    let ground = |point: Vec3| terrain.sample(point.x, point.z).height_y_m;
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    profile.pose_locals(rig, &StandardPose::REST, &mut locals);
    rig.world_matrices(&locals, &mut worlds);
    let scale = hip_height_m / profile.hip_height_m();
    let rest = |bone| worlds[profile.node(bone).unwrap()].translation() * scale;
    let (ankle_rest, toe_rest) = (rest(StandardBone::LeftFoot), rest(StandardBone::LeftToes));
    let (ankle_rest_y, toe_rest_y) = (ankle_rest.y, toe_rest.y);
    let foot_rest = (toe_rest - ankle_rest).normalized().unwrap();
    let mut walked = Walked {
        least_clearance_m: f32::MAX,
        least_hip_share: f32::MAX,
        least_knee_deg: f32::MAX,
        most_ankle_over_hips_m: f32::MIN,
        duration_s: gait.duration_s(),
        ..Walked::default()
    };
    let mut was: Option<[(bool, Vec3, Vec3, f32); 2]> = None;
    let mut hips_was: Vec<Vec3> = Vec::new();
    let mut knees_was: Vec<[f32; 2]> = Vec::new();
    let mut straight_frames = [0_usize; 2];
    let frames = (gait.duration_s() * FPS).floor() as usize;
    for frame in 0..=frames {
        let time_s = frame as f32 / FPS;
        let posed = gait.pose_at(rig, profile, time_s, &mut locals, &mut worlds);
        // Measured as the game shows it: as a standard pose through the joint guard.
        let mut shown = profile.standard_pose(rig, &locals);
        enforce_humanoid_limits(&mut shown);
        profile.pose_locals(rig, &shown, &mut locals);
        rig.world_matrices(&locals, &mut worlds);
        let at = |bone| {
            posed
                .figure_placed
                .transform_point(worlds[profile.node(bone).unwrap()].translation())
        };
        let planted = |phase| matches!(phase, FootPhase::Stance { .. });
        let knee = |upper, lower, foot| {
            let (hip, knee, ankle) = (at(upper), at(lower), at(foot));
            let (thigh, shin) = (knee - hip, ankle - knee);
            (thigh.dot(shin) / (thigh.length() * shin.length()).max(1e-6))
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees()
        };
        let now = [
            (
                planted(posed.phases.left),
                at(StandardBone::LeftFoot),
                at(StandardBone::LeftToes),
                knee(
                    StandardBone::LeftUpperLeg,
                    StandardBone::LeftLowerLeg,
                    StandardBone::LeftFoot,
                ),
            ),
            (
                planted(posed.phases.right),
                at(StandardBone::RightFoot),
                at(StandardBone::RightToes),
                knee(
                    StandardBone::RightUpperLeg,
                    StandardBone::RightLowerLeg,
                    StandardBone::RightFoot,
                ),
            ),
        ];
        for (side, (planted, _, _, knee_deg)) in now.into_iter().enumerate() {
            straight_frames[side] = if !planted && knee_deg < 6.0 {
                straight_frames[side] + 1
            } else {
                0
            };
            walked.longest_straight_swing_s = walked
                .longest_straight_swing_s
                .max(straight_frames[side] as f32 / FPS);
        }
        for (_, ankle, toe, knee_deg) in now {
            // A pitched foot's joints are nearer its sole's lowest point than a flat one's (a
            // foot kicked back heel-up has its sole behind its ankle, not under it); they
            // still keep off the ground.
            let upright = (toe - ankle)
                .normalized()
                .map_or(1.0, |foot| foot.dot(foot_rest).max(0.0));
            let clearance = (toe.y - ground(toe) - (toe_rest_y * upright).max(0.02))
                .min(ankle.y - ground(ankle) - (ankle_rest_y * upright).max(0.04));
            walked.least_clearance_m = walked.least_clearance_m.min(clearance);
            walked.least_knee_deg = walked.least_knee_deg.min(knee_deg);
            walked.most_knee_deg = walked.most_knee_deg.max(knee_deg);
        }
        knees_was.push([now[0].3, now[1].3]);
        if let [.., before, _, middle, _, after] = knees_was[..] {
            walked.knee_flicks += (0..2)
                .filter(|&side| middle[side] < 12.0 && before[side] > 30.0 && after[side] > 30.0)
                .count();
        }
        let hips = at(StandardBone::Hips);
        for (_, ankle, ..) in now {
            walked.most_ankle_over_hips_m = walked.most_ankle_over_hips_m.max(ankle.y - hips.y);
        }
        let lower_ground = ground(now[0].1).min(ground(now[1].1));
        let share = (hips.y - lower_ground) / hip_height_m;
        walked.least_hip_share = walked.least_hip_share.min(share);
        walked.most_hip_share = walked.most_hip_share.max(share);
        walked.end_hips = hips;
        if let [.., before, last] = hips_was[..] {
            let accel = (hips - last * 2.0 + before) * (FPS * FPS);
            walked.most_forward_accel_m_s2 = walked.most_forward_accel_m_s2.max(accel.z.abs());
            walked.most_vertical_accel_m_s2 = walked.most_vertical_accel_m_s2.max(accel.y.abs());
        }
        hips_was.push(hips);
        if let Some(was) = was {
            for ((planted_then, _, toe_then, knee_then), (planted_now, ankle, toe, knee_now)) in
                was.into_iter().zip(now)
            {
                walked.most_knee_step_deg =
                    walked.most_knee_step_deg.max((knee_now - knee_then).abs());
                // A foot rolling down from its heel swings its toes; a planted sole does not move.
                let toes_down = toe.y - ground(toe) - toe_rest_y < 0.01
                    && toe_then.y - ground(toe_then) - toe_rest_y < 0.01;
                if planted_then && planted_now && toes_down {
                    let slide = Vec3::new(toe.x - toe_then.x, 0.0, toe.z - toe_then.z).length();
                    walked.most_slide_m = walked.most_slide_m.max(slide);
                }
                if !planted_then && planted_now {
                    // One plane under the sole: the ground midway is midway between its ends.
                    // (A sole longer than a tread stands on the ball of its foot: from the
                    // toe joint to the toes' tip.)
                    let ahead = toe + (toe - ankle) * 0.5;
                    let behind = if overhangs { toe } else { ankle };
                    let middle = ground((behind + ahead) * 0.5);
                    if (middle - 0.5 * (ground(behind) + ground(ahead))).abs() > 0.015 {
                        walked.on_edge_landings += 1;
                    }
                    walked.landing_grounds_m.push(ground(behind));
                }
            }
        }
        was = Some(now);
    }
    walked
}

/// A figure paced through every level of its walk and run and back down goes from a stand to
/// a stand on planted feet, reaches each pace's speed, and changes speed no faster than its
/// acceleration and braking allow (no pop, no snap, no jump of the hips' speed).
#[test]
fn a_paced_walk_goes_through_every_level_from_a_stand_to_a_stand() {
    let cues = [
        (0.0, PaceLevel::Walk1),
        (4.0, PaceLevel::Walk2),
        (8.0, PaceLevel::Walk3),
        (13.0, PaceLevel::Run1),
        (20.0, PaceLevel::Run2),
        (30.0, PaceLevel::Run3),
        (44.0, PaceLevel::Run1),
        (52.0, PaceLevel::Walk2),
        (57.0, PaceLevel::Walk1),
    ];
    let distance_m = 61.0;
    let pacing = PacePlan::new(
        cues.into_iter()
            .map(|(at_m, pace)| PaceCue { at_m, pace })
            .collect(),
    );
    let flat = FlatSurface { height_y_m: 0.0 };
    let ramp = RampSurface {
        slope_rad: 10_f32.to_radians(),
        yaw_rad: 0.0,
    };
    let floors: [(&str, &dyn TerrainSurface); 2] = [("flat", &flat), ("ramp", &ramp)];
    let mut failures = Vec::new();
    for ((id, rig, profile, height_m), (floor, terrain)) in figures()
        .into_iter()
        .flat_map(|figure| floors.map(|floor| (figure.clone(), floor)))
    {
        let level = floor == "flat";
        let id = format!("{id} on {floor}");
        let hip_height_m = height_m * HIP_SHARE_OF_HEIGHT;
        let idle = std::fs::read(models().join("clips/combat_idle.clip.json")).expect("a clip");
        let stand = StandardClip::from_json(&idle)
            .expect("the clip reads")
            .sample(0.0, true);
        // A short figure covers the same cues in more steps: its paces are its own.
        let scale = hip_height_m / (STANDARD_HEIGHT_M * HIP_SHARE_OF_HEIGHT);
        let pacing = PacePlan {
            cues: pacing
                .cues
                .iter()
                .map(|cue| PaceCue {
                    at_m: cue.at_m * scale,
                    pace: cue.pace,
                })
                .collect(),
            ..pacing.clone()
        };
        let gait = ProceduralGait::plan_paced(
            &rig,
            &profile,
            ProceduralGaitSpec {
                start_xz: [0.0, 0.0],
                heading_rad: 0.0,
                distance_m: distance_m * scale,
                hip_height_m,
            },
            &cycle("walk", hip_height_m),
            &cycle("run", hip_height_m),
            &stand,
            &pacing,
            terrain,
        )
        .expect("the figure walks and runs");
        let walked = measured(&rig, &profile, hip_height_m, &gait, terrain, None);
        // When the hips are how far along.
        let frames = (gait.duration_s() * FPS) as usize;
        let mut along = 0.0;
        let mut passed: Vec<(f32, f32)> = Vec::new();
        for frame in 0..=frames {
            let time_s = frame as f32 / FPS;
            along += gait.speed_at(time_s) / FPS;
            passed.push((along, time_s));
        }
        let when = |at_m: f32| {
            passed
                .iter()
                .find(|(along, _)| *along >= at_m)
                .map_or(gait.duration_s(), |&(_, time_s)| time_s)
        };
        let mut checks = vec![
            (
                "a planted foot slides (m)",
                walked.most_slide_m < 0.005,
                walked.most_slide_m,
            ),
            (
                "a foot sinks (m)",
                walked.least_clearance_m > -0.03,
                walked.least_clearance_m,
            ),
            (
                "the hips sink (hip heights)",
                walked.least_hip_share > 0.6,
                walked.least_hip_share,
            ),
            (
                // A sprint turns the run's knees over a quarter faster.
                "a knee snaps (degrees a frame)",
                walked.most_knee_step_deg < 50.0,
                walked.most_knee_step_deg,
            ),
            (
                "a knee locks straight for a frame (times)",
                !level || walked.knee_flicks == 0,
                walked.knee_flicks as f32,
            ),
            (
                "the hips' speed jumps (m/s^2)",
                walked.most_forward_accel_m_s2 < 14.0,
                walked.most_forward_accel_m_s2,
            ),
            (
                "it does not start from a stand (m/s)",
                gait.speed_at(0.0) < 0.3,
                gait.speed_at(0.0),
            ),
            (
                "it does not come to a stand (m/s)",
                gait.speed_at(gait.duration_s()) < 0.3,
                gait.speed_at(gait.duration_s()),
            ),
            (
                "it does not stop at the end of its way (m)",
                (walked.end_hips.z - distance_m * scale).abs() < 0.1,
                walked.end_hips.z,
            ),
        ];
        let steps: Vec<_> = gait.footsteps().collect();
        let (first, last) = (
            (steps[0].heel.z - steps[1].heel.z).abs(),
            (steps[steps.len() - 1].heel.z - steps[steps.len() - 2].heel.z).abs(),
        );
        checks.push((
            "its feet are not side by side at the start (m)",
            first < 0.01,
            first,
        ));
        checks.push((
            "its feet are not side by side at the end (m)",
            last < 0.01,
            last,
        ));
        // (A climb slows every pace: its speeds are checked on the level.)
        for (index, cue) in pacing.cues.iter().enumerate().filter(|_| level) {
            let until = pacing
                .cues
                .get(index + 1)
                .map_or(distance_m * scale, |next| next.at_m);
            let time_s = when(0.5 * (cue.at_m + until));
            let (speed, wanted) = (gait.speed_at(time_s), gait.pace_speed_m_s(cue.pace));
            if (speed / wanted - 1.0).abs() > 0.12 || gait.pace_at(time_s) != Some(cue.pace) {
                failures.push(format!(
                    "{id}: {:?} from {:.1} m goes {speed:.2} m/s, not {wanted:.2} ({:?})",
                    cue.pace,
                    cue.at_m,
                    gait.pace_at(time_s)
                ));
            }
        }
        println!(
            "{id:<15} paced  knee step {:4.1} accel fwd {:5.1} slide {:.4} t {:.1}s",
            walked.most_knee_step_deg,
            walked.most_forward_accel_m_s2,
            walked.most_slide_m,
            gait.duration_s()
        );
        for (what, holds, value) in checks {
            if !holds {
                failures.push(format!("{id}: {what}: {value:.3}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The human staircase: 0.20 m risers and 0.32 m treads, the size the game's places are built
/// at whoever stands in them.
const HUMAN_STAIRS: StairSurface = StairSurface {
    step_height_m: 0.2,
    tread_depth_m: 0.32,
    yaw_rad: 0.0,
    step_count: 6,
};
/// The tallest riser that is an ordinary step for a body, as a share of its hip height: a
/// taller one is a climb.
const ORDINARY_RISER_SHARE: f32 = 0.25;

/// A floor a figure is walked over.
struct Floor<'a> {
    name: &'static str,
    terrain: &'a dyn TerrainSurface,
    /// Its flight of stairs, if it is one.
    stairs: Option<StairSurface>,
    /// The size its lengths are built at: the figure's own, or 1 for the human staircase.
    size: f32,
    /// Whether it is built to the figure's own size.
    own: bool,
}

/// Every battle figure walks and runs on planned footsteps over two kinds of floor.
///
/// Floors of its own size: a level floor, a ramp, and stairs with the human staircase's
/// risers and treads at the figure's size (its hip height over the standard figure's). Here
/// the strict rule holds for every body: no planted foot slides, no foot sinks, every landing
/// has its whole sole on one tread, the knees never snap (28 degrees a frame at the most for
/// a walk, 40 for a run), the walk arrives standing, and a walk takes every tread.
///
/// The human staircase (0.20 m risers, 0.32 m treads), for every body of another size,
/// because the game's places are built at human size and a goblin or an ogre stands in them
/// too. Two rules differ there:
///
/// - The oversize foot. A sole longer than a tread (the ankle to half a foot past the toe
///   joint, against the tread's depth) may overhang it: the ball of the foot stands on the
///   tread, so the landing is checked from the toe joint to the toes' tip, and its heel may
///   hang behind the tread's edge. Nothing is under the surface under that supporting part
///   (the sink check holds as on any floor).
/// - The knee. A walk's knees turn 28 degrees a frame at the most where the riser is an
///   ordinary step for the body (at most a quarter of its hip height), and 40 for a smaller
///   body, for which the riser is a climb. A run's turn 40 at the most, as everywhere.
///
/// A walk still takes every tread there unless the figure stands over 2 m (it may take two
/// at a stride).
#[test]
fn every_figure_walks_and_runs_over_every_floor_on_planned_footsteps() {
    let flat = FlatSurface { height_y_m: 0.0 };
    let ramp = RampSurface {
        slope_rad: 20.0_f32.to_radians(),
        yaw_rad: 0.0,
    };
    let mut failures = Vec::new();
    for (id, rig, profile, height_m) in figures() {
        let hip_height_m = height_m * HIP_SHARE_OF_HEIGHT;
        let size = height_m / STANDARD_HEIGHT_M;
        let own_stairs = StairSurface {
            step_height_m: HUMAN_STAIRS.step_height_m * size,
            tread_depth_m: HUMAN_STAIRS.tread_depth_m * size,
            ..HUMAN_STAIRS
        };
        let own = |name, stairs| Floor {
            name,
            terrain: &flat,
            stairs,
            size,
            own: true,
        };
        let mut floors = vec![
            own("flat", None),
            Floor {
                terrain: &ramp,
                ..own("ramp", None)
            },
            Floor {
                terrain: &own_stairs,
                ..own("stairs", Some(own_stairs))
            },
        ];
        // (The standard figure's own stairs are the human staircase.)
        if size != 1.0 {
            floors.push(Floor {
                name: "human stairs",
                terrain: &HUMAN_STAIRS,
                stairs: Some(HUMAN_STAIRS),
                size: 1.0,
                own: false,
            });
        }
        println!(
            "{id}: {height_m} m, size {size:.2}, sole {:.3} m",
            sole_m(&rig, &profile, hip_height_m)
        );
        for clip_id in ["walk", "run", "sneaky_walk", "agile_sprint"] {
            // From several starts, so the feet meet the stairs at different points of the stride.
            let starts = floors
                .iter()
                .flat_map(|floor| [-1.5, -2.4, -4.2].map(|start_z_m| (floor, start_z_m)));
            for (floor, start_z_m) in starts {
                let (name, terrain) = (floor.name, floor.terrain);
                let walked = walk_over(
                    &rig,
                    &profile,
                    height_m,
                    clip_id,
                    terrain,
                    floor.stairs.map(|stairs| stairs.tread_depth_m),
                    start_z_m * floor.size,
                    (6.0 - 1.5 - start_z_m) * floor.size,
                );
                let ground_end = terrain
                    .sample(walked.end_hips.x, walked.end_hips.z)
                    .height_y_m;
                let every_tread = floor.stairs.is_none_or(|stairs| {
                    (1..=stairs.step_count).all(|tread| {
                        walked.landing_grounds_m.iter().any(|ground| {
                            (ground - stairs.step_height_m * tread as f32).abs() < 0.01
                        })
                    })
                });
                let runs = matches!(clip_id, "run" | "agile_sprint");
                let climbs = floor.stairs.is_some_and(|stairs| {
                    stairs.step_height_m > ORDINARY_RISER_SHARE * hip_height_m
                });
                let checks = [
                    (
                        "a planted foot slides (m)",
                        walked.most_slide_m < 0.005,
                        walked.most_slide_m,
                    ),
                    (
                        "feet land across an edge",
                        walked.on_edge_landings == 0,
                        walked.on_edge_landings as f32,
                    ),
                    (
                        "a foot sinks (m)",
                        walked.least_clearance_m > -0.02,
                        walked.least_clearance_m,
                    ),
                    (
                        "the hips sink (hip heights)",
                        walked.least_hip_share > 0.6,
                        walked.least_hip_share,
                    ),
                    (
                        "a foot swings up over the hips (m)",
                        walked.most_ankle_over_hips_m < 0.0,
                        walked.most_ankle_over_hips_m,
                    ),
                    (
                        "a swinging leg is pulled straight (s)",
                        walked.longest_straight_swing_s < 0.1,
                        walked.longest_straight_swing_s,
                    ),
                    (
                        "a knee snaps (degrees a frame)",
                        // A run's knees swing faster than a walk's, and so do a body's for
                        // which the riser is a climb.
                        walked.most_knee_step_deg < if runs || climbs { 40.0 } else { 28.0 },
                        walked.most_knee_step_deg,
                    ),
                    (
                        "the hips' speed jumps (m/s^2)",
                        walked.most_forward_accel_m_s2 < if runs { 14.0 } else { 7.0 },
                        walked.most_forward_accel_m_s2,
                    ),
                    (
                        "the walk does not arrive standing (hips' height, m)",
                        walked.end_hips.z > 4.0 * floor.size
                            && walked.end_hips.y > ground_end + 0.3 * height_m,
                        walked.end_hips.y - ground_end,
                    ),
                    (
                        "a walk skips a tread",
                        clip_id != "walk" || (!floor.own && height_m > 2.0) || every_tread,
                        0.0,
                    ),
                ];
                for (what, held, value) in checks {
                    if !held {
                        failures.push(format!(
                            "{id} ({height_m} m) {clip_id} on {name} from {start_z_m}: {what}: \
                             {value:.3}"
                        ));
                    }
                }
                println!(
                    "{id:7} {clip_id:12} {name:12} knee {:5.1}..{:5.1} step {:4.1} hips \
                     {:.2}..{:.2} accel fwd {:5.1} up {:5.1} clear {:+.3} t {:.1}s",
                    walked.least_knee_deg,
                    walked.most_knee_deg,
                    walked.most_knee_step_deg,
                    walked.least_hip_share,
                    walked.most_hip_share,
                    walked.most_forward_accel_m_s2,
                    walked.most_vertical_accel_m_s2,
                    walked.least_clearance_m,
                    walked.duration_s,
                );
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
