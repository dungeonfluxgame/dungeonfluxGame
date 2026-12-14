//! Animates every built-in battle model with every weapon class of the motion database, by the
//! calls a game makes (the README's "Integration"), and prints what it measured:
//! `cargo run -p df-anim --example animate_any_model -- <battle asset root> [model id]`.
//!
//! The root holds `models/manifest.json` (the models, by id, under `characters`),
//! `models/skeletons.json` (their bone conventions), `models/motions.json` (the motion
//! database's index, its clips beside it) and `data/heights.json` (how tall each stands).
//! No model is named here and none is treated apart: each is read from the manifest, sized
//! from the height table and retargeted through its convention.
//!
//! Each model plays one script per weapon class, and one with no weapon class (the moves for
//! any weapon), 30 frames a second on flat ground: it stands, walks and runs up through every
//! pace and back down, turns as it walks, stands on guard, plays every move the class has a
//! clip of its own for from a stand (a move that ends on the ground is followed by the get-up
//! that starts there), then its attacks over the legs at every pace in turn, from the slowest
//! walk to the fastest run. One class is played again left-handed.
//!
//! One line a script: its frames; the most any bone turns in one frame, and the frame, bone
//! and step of the script where it does; how far under and over the floor a planted foot's
//! ankle stands from where it rests (negative: sunk); the furthest a planted foot slides from
//! where it planted; how many values were not finite; how many moves the machine did not
//! start. The limits a model is held to are [`Limits::HELD`], asserted by this file's test
//! for a short form of the script on every model.
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use df_anim::{
    ActOutcome, ActionBody, BodyProportions, BodyRest, DefenceKind, FlatSurface,
    FootPlacementConfig, FootPlacementEngine, FootPlacementFrame, Handedness, MotionDatabase,
    MotionFit, MotionKind, MotionMachineConfig, MotionMove, PaceLevel,
};
use df_rig::{
    Conventions, Mat4, Quat, Rig, RigProfile, RiggedModel, StandardBone, Transform, Vec3,
    WeaponClass,
};
use serde_json::Value;

const USAGE: &str = "usage: animate_any_model <battle asset root> [model id]";
const FPS: f32 = 30.0;
/// A figure's hip height as a share of its height (the preview's sizing).
const HIP_SHARE_OF_HEIGHT: f32 = 0.53;
/// How long each pace is kept, and how long a figure stands between moves, in seconds.
const PACE_S: f32 = 1.5;
const SHORT_PACE_S: f32 = 1.0;
const SETTLE_S: f32 = 0.5;
/// How long a held or looping move is kept before it is let go, in seconds.
const HOLD_S: f32 = 1.0;
/// How fast the figure turns as it walks, in degrees a second.
const TURN_DEG_S: f32 = 90.0;
/// The longest one move may take before the script goes on, in seconds.
const MOST_MOVE_S: f32 = 20.0;

/// What a script may measure at most.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// The most a bone may turn in one frame, in degrees (the README's "Smooth tweens").
    turn_deg: f32,
    /// The furthest a planted foot may slide from where it planted, in hip heights.
    slide_share: f32,
    /// The deepest a planted foot's ankle may stand under where it rests, in hip heights.
    sink_share: f32,
}

impl Limits {
    const HELD: Self = Self {
        turn_deg: 40.0,
        slide_share: 0.03,
        sink_share: 0.03,
    };
}

/// A built-in model, ready to pose.
struct Model {
    id: String,
    rig: Rig,
    profile: RigProfile,
    hip_height_m: f32,
}

fn read(root: &Path, file: &str) -> Result<Vec<u8>, String> {
    let path: PathBuf = root.join(file);
    std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
}

fn read_json(root: &Path, file: &str) -> Result<Value, String> {
    serde_json::from_slice(&read(root, file)?).map_err(|error| format!("{file}: {error}"))
}

/// Every model of the manifest under `root`, in its order.
fn models(root: &Path) -> Result<Vec<Model>, String> {
    let manifest = read_json(root, "models/manifest.json")?;
    let heights = read_json(root, "data/heights.json")?;
    let conventions = Conventions::from_json(&read(root, "models/skeletons.json")?)
        .map_err(|error| error.to_string())?;
    let characters = manifest["characters"]
        .as_object()
        .ok_or("the manifest lists no characters")?;
    characters
        .iter()
        .map(|(id, entry)| {
            let field = |key: &str| {
                entry[key]
                    .as_str()
                    .ok_or_else(|| format!("{id}: the manifest gives no {key}"))
            };
            let glb = read(root, &format!("models/{}", field("model")?))?;
            let rig = RiggedModel::from_glb(&glb)
                .map_err(|error| format!("{id}: {error}"))?
                .rig;
            let convention = conventions
                .get(field("convention")?)
                .map_err(|error| format!("{id}: {error}"))?;
            let profile =
                RigProfile::new(&rig, convention).map_err(|error| format!("{id}: {error}"))?;
            // A creature with no species listed stands as tall as its size.
            let size = field("size")?;
            let height_m = entry["species"]
                .as_str()
                .and_then(|species| heights["species"][species][size]["height_m"].as_f64())
                .or_else(|| heights["sizes"][size].as_f64())
                .ok_or_else(|| format!("{id}: the height table has no {size}"))?;
            Ok(Model {
                id: id.clone(),
                rig,
                profile,
                hip_height_m: height_m as f32 * HIP_SHARE_OF_HEIGHT,
            })
        })
        .collect()
}

fn database(root: &Path) -> Result<MotionDatabase, String> {
    let index = read(root, "models/motions.json")?;
    MotionDatabase::load(&index, |file| read(root, &format!("models/{file}")).ok())
        .map_err(|error| error.to_string())
}

/// One step of a script.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// Travels at a pace (`None`: stands), turning so many degrees a second, for a time.
    Travel {
        pace: Option<PaceLevel>,
        turn_deg_s: f32,
        for_s: f32,
    },
    /// Plays a move to its end, then stands or travels on for the settling time.
    Play(MotionMove),
}

impl Step {
    fn label(self) -> String {
        match self {
            Self::Travel { pace: None, .. } => "stand".to_owned(),
            Self::Travel {
                pace: Some(pace),
                turn_deg_s,
                ..
            } if turn_deg_s != 0.0 => format!("{pace:?} turning"),
            Self::Travel {
                pace: Some(pace), ..
            } => format!("{pace:?}"),
            Self::Play(motion) => motion.key(),
        }
    }
}

/// Which form of the script a figure plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// The whole script (see the file's head).
    Whole,
    /// Each pace a second and, of the moves for any weapon, a dodge, a parry and a hit
    /// reaction only.
    Short,
    /// Travel only: each pace a second, no move from a stand, and over the legs one attack
    /// a pace (another at each pace).
    Travel,
}

/// The script of a figure holding `weapon`, in `form`.
fn script(database: &MotionDatabase, weapon: Option<WeaponClass>, form: Form) -> Vec<Step> {
    let pace_s = if form == Form::Whole {
        PACE_S
    } else {
        SHORT_PACE_S
    };
    let travel = |pace: Option<PaceLevel>, turn_deg_s: f32| Step::Travel {
        pace,
        turn_deg_s,
        for_s: pace_s,
    };
    let mut steps = vec![travel(None, 0.0)];
    let paces = PaceLevel::ALL;
    steps.extend(paces.iter().map(|pace| travel(Some(*pace), 0.0)));
    steps.extend(
        paces
            .iter()
            .rev()
            .skip(1)
            .map(|pace| travel(Some(*pace), 0.0)),
    );
    steps.push(travel(Some(PaceLevel::Walk2), TURN_DEG_S));
    steps.push(travel(Some(PaceLevel::Walk2), -TURN_DEG_S));
    steps.push(travel(None, 0.0));

    // The moves played from a stand: the class's own, and in the short form a dodge, a parry
    // and a hit reaction of those for any weapon.
    let answer = |motion| {
        database
            .answer(weapon, motion, MotionFit::WholeBody, 0)
            .ok()
    };
    let moves = database.moves(weapon);
    let own = |motion: &MotionMove| {
        answer(*motion).is_some_and(|answer| answer.record.weapon_class == weapon)
    };
    let mut played: Vec<MotionMove> = moves.iter().copied().filter(own).collect();
    if form == Form::Short {
        let first = |wanted: &dyn Fn(MotionMove) -> bool| {
            moves.iter().copied().find(|motion| wanted(*motion))
        };
        let extras = [
            first(&|motion| motion.defence_kind() == Some(DefenceKind::Dodge)),
            first(&|motion| motion.defence_kind() == Some(DefenceKind::Parry)),
            first(&|motion| motion.kind() == MotionKind::Reaction),
        ];
        for motion in extras.into_iter().flatten() {
            if !played.contains(&motion) {
                played.push(motion);
            }
        }
    }
    // A move is played from the rest it starts in: one that ends on the ground is followed
    // by the first move that starts there and ends on guard.
    let actions: Vec<_> = played
        .iter()
        .filter_map(|motion| Some((*motion, answer(*motion)?)))
        .filter(|(_, answer)| answer.action().is_some())
        .collect();
    for (motion, answer) in &actions {
        if form == Form::Travel || answer.starts != BodyRest::Guard {
            continue;
        }
        steps.push(Step::Play(*motion));
        if answer.ends != BodyRest::Guard {
            let up = actions
                .iter()
                .find(|(_, up)| up.starts == answer.ends && up.ends == BodyRest::Guard);
            match up {
                Some((up, _)) => steps.push(Step::Play(*up)),
                // No get-up: the figure cannot stand again, so the move is not played.
                None => {
                    steps.pop();
                }
            }
        }
    }

    // Its attacks over the legs, at every pace: those the legs keep travelling under.
    let over_the_legs: Vec<Step> = actions
        .iter()
        .filter(|(motion, answer)| {
            motion.kind() == MotionKind::Attack && answer.body == ActionBody::UpperBodyWhenMoving
        })
        .map(|(motion, _)| Step::Play(*motion))
        .collect();
    if !over_the_legs.is_empty() {
        for (level, pace) in paces.into_iter().enumerate() {
            steps.push(travel(Some(pace), 0.0));
            if form == Form::Travel {
                steps.push(over_the_legs[level % over_the_legs.len()]);
            } else {
                steps.extend(over_the_legs.iter().copied());
            }
        }
        steps.push(travel(None, 0.0));
    }
    steps
}

/// What one script measured.
#[derive(Debug, Clone, PartialEq)]
struct Measured {
    frames: usize,
    /// The most a bone turned in one frame, in degrees, and the frame, bone and step.
    worst_turn_deg: f32,
    worst_turn_at: (usize, StandardBone, String),
    /// The lowest and highest a planted foot's ankle stood from where it rests on the floor,
    /// in metres.
    lowest_foot_m: f32,
    highest_foot_m: f32,
    /// The furthest a planted foot slid from where it planted, in metres, and the step.
    worst_slide_m: f32,
    worst_slide_at: String,
    /// Pose values that were not finite.
    non_finite: usize,
    /// Moves the machine did not start.
    not_started: usize,
    hip_height_m: f32,
}

impl Measured {
    fn line(&self, model: &str, played: &str) -> String {
        let (frame, bone, step) = &self.worst_turn_at;
        format!(
            "{model:<9} {played:<28} frames {:>5}  turn {:>5.1} deg (frame {frame}, {}, {step})  \
             foot {:>+5.1}..{:>+5.1} cm  slide {:>4.1} cm ({})  non-finite {}  not started {}",
            self.frames,
            self.worst_turn_deg,
            bone.key(),
            self.lowest_foot_m * 100.0,
            self.highest_foot_m * 100.0,
            self.worst_slide_m * 100.0,
            self.worst_slide_at,
            self.non_finite,
            self.not_started,
        )
    }

    /// What of `limits` the script broke, if anything.
    fn broken(&self, limits: Limits) -> Vec<String> {
        let mut broken = Vec::new();
        if self.non_finite > 0 {
            broken.push(format!("{} values are not finite", self.non_finite));
        }
        if self.not_started > 0 {
            broken.push(format!("{} moves did not start", self.not_started));
        }
        if self.worst_turn_deg > limits.turn_deg {
            let (frame, bone, step) = &self.worst_turn_at;
            broken.push(format!(
                "{} turns {:.1} degrees in frame {frame} ({step})",
                bone.key(),
                self.worst_turn_deg
            ));
        }
        if self.worst_slide_m > limits.slide_share * self.hip_height_m {
            broken.push(format!(
                "a planted foot slides {:.1} cm ({})",
                self.worst_slide_m * 100.0,
                self.worst_slide_at
            ));
        }
        if self.lowest_foot_m < -limits.sink_share * self.hip_height_m {
            broken.push(format!(
                "a planted foot sinks {:.1} cm",
                -self.lowest_foot_m * 100.0
            ));
        }
        broken
    }
}

/// Plays `steps` on `model` as a game would: the database builds the figure's machine, the
/// machine poses it each frame, the caller moves and turns the figure, and the foot placement
/// puts its feet on the ground.
fn animate(
    model: &Model,
    database: &MotionDatabase,
    weapon: Option<WeaponClass>,
    handedness: Handedness,
    steps: &[Step],
) -> Result<Measured, String> {
    let Model {
        rig,
        profile,
        hip_height_m,
        ..
    } = model;
    let refused = |error: df_anim::AnimError| error.to_string();
    let body = BodyProportions::standard(*hip_height_m);
    let mut machine = database
        .machine(&body, weapon, handedness, MotionMachineConfig::default())
        .map_err(refused)?;
    let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
    let terrain = FlatSurface { height_y_m: 0.0 };
    let scale = hip_height_m / profile.hip_height_m();
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());

    // Where each ankle rests over the floor, and the nodes measured.
    profile.pose_locals(rig, profile.bind_pose(), &mut locals);
    rig.world_matrices(&locals, &mut worlds);
    let ankles = [StandardBone::LeftFoot, StandardBone::RightFoot]
        .map(|bone| profile.node(bone).ok_or("the model has no ankles"));
    let ankles = [ankles[0]?, ankles[1]?];
    let rests_m = ankles.map(|node| worlds[node].translation().y * scale);

    let mut measured = Measured {
        frames: 0,
        worst_turn_deg: 0.0,
        worst_turn_at: (0, StandardBone::Hips, String::new()),
        lowest_foot_m: 0.0,
        highest_foot_m: 0.0,
        worst_slide_m: 0.0,
        worst_slide_at: String::new(),
        non_finite: 0,
        not_started: 0,
        hip_height_m: *hip_height_m,
    };
    let (mut origin, mut heading_rad) = (Vec3::ZERO, 0.0_f32);
    let mut last: Option<[Quat; StandardBone::ALL.len()]> = None;
    let mut planted_at: [Option<Vec3>; 2] = [None, None];
    let dt_s = 1.0 / FPS;
    for step in steps {
        let label = step.label();
        let (turn_deg_s, mut left_s, mut playing) = match *step {
            Step::Travel {
                pace,
                turn_deg_s,
                for_s,
            } => {
                machine.set_pace(pace);
                (turn_deg_s, for_s, false)
            }
            Step::Play(motion) => {
                let outcome = machine.play(database, motion, 0).map_err(refused)?;
                if outcome != ActOutcome::Started {
                    measured.not_started += 1;
                }
                (0.0, MOST_MOVE_S, true)
            }
        };
        let mut played_s = 0.0_f32;
        let mut let_go = false;
        while left_s > 0.0 {
            let out = machine.advance(dt_s);
            left_s -= dt_s;
            played_s += dt_s;
            // A move over, the figure stands (or runs on) a moment before the next.
            if playing && out.action.is_none() {
                (playing, left_s) = (false, SETTLE_S);
            }
            // A held or looping move is let go a moment after it would have ended.
            if playing
                && !let_go
                && let Step::Play(motion) = *step
            {
                let fit = if machine.asked_to_travel() {
                    MotionFit::Overlay
                } else {
                    MotionFit::WholeBody
                };
                let answer = database.answer(weapon, motion, fit, 0).map_err(refused)?;
                let kept = answer.holds || answer.loops;
                if kept && played_s >= answer.length_s.min(HOLD_S) + HOLD_S {
                    machine.release_hold();
                    let_go = true;
                }
            }

            // The caller's part: turn and move the figure, then place its feet.
            heading_rad += turn_deg_s.to_radians() * dt_s;
            let turn = Quat::from_axis_angle(Vec3::UP, heading_rad);
            origin = origin + turn.rotate(Vec3::new(0.0, 0.0, out.speed_m_s * dt_s));
            let placed: Mat4 = Transform {
                translation: origin,
                rotation: turn,
                scale: Vec3::splat(scale),
            }
            .matrix();
            // The engine is told when the body is off its feet and hands them over itself.
            let report = engine.solve(
                FootPlacementFrame {
                    rig,
                    profile,
                    pose: &out.pose,
                    figure_placed: placed,
                    terrain: &terrain,
                    phases: out.phases,
                    dt_s,
                    stride_scale: 1.0,
                    off_feet: out.off_feet,
                },
                &mut locals,
                &mut worlds,
            );

            // What the model shows: its standard pose read back from the rig.
            let shown = profile.standard_pose(rig, &locals);
            let turns = StandardBone::ALL.map(|bone| shown.rotation(bone));
            let travel = shown.hips_travel();
            measured.non_finite += turns
                .iter()
                .flat_map(|turn| turn.to_array())
                .chain(travel.to_array())
                .filter(|value| !value.is_finite())
                .count();
            if let Some(last) = last {
                for (bone, (now, was)) in StandardBone::ALL.into_iter().zip(turns.iter().zip(last))
                {
                    let turned = now.angle_to(was).to_degrees();
                    if turned > measured.worst_turn_deg {
                        measured.worst_turn_deg = turned;
                        measured.worst_turn_at = (measured.frames, bone, label.clone());
                    }
                }
            }
            last = Some(turns);
            let planted = if out.off_feet {
                [false; 2]
            } else {
                [report.left.planted, report.right.planted]
            };
            for side in 0..2 {
                if !planted[side] {
                    planted_at[side] = None;
                    continue;
                }
                let ankle = placed.transform_point(worlds[ankles[side]].translation());
                let over_m = ankle.y - rests_m[side];
                measured.lowest_foot_m = measured.lowest_foot_m.min(over_m);
                measured.highest_foot_m = measured.highest_foot_m.max(over_m);
                let anchor = *planted_at[side].get_or_insert(ankle);
                let slid_m = Vec3::new(ankle.x - anchor.x, 0.0, ankle.z - anchor.z).length();
                if slid_m > measured.worst_slide_m {
                    measured.worst_slide_m = slid_m;
                    measured.worst_slide_at = label.clone();
                }
            }
            measured.frames += 1;
        }
    }
    Ok(measured)
}

fn class_name(weapon: Option<WeaponClass>) -> &'static str {
    weapon.map_or("any weapon", WeaponClass::key)
}

fn run(root: &Path, only: Option<&str>) -> Result<Vec<String>, String> {
    let database = database(root)?;
    let classes = database.weapon_classes();
    let mut rows: Vec<(f32, String)> = Vec::new();
    for model in models(root)? {
        if only.is_some_and(|only| only != model.id) {
            continue;
        }
        let played = classes
            .iter()
            .map(|class| (Some(*class), Handedness::Right))
            .chain([(None, Handedness::Right)])
            .chain(
                classes
                    .first()
                    .map(|class| (Some(*class), Handedness::Left)),
            );
        for (weapon, handedness) in played {
            let steps = script(&database, weapon, Form::Whole);
            let measured = animate(&model, &database, weapon, handedness, &steps)?;
            let name = match handedness {
                Handedness::Right => class_name(weapon).to_owned(),
                Handedness::Left => format!("{} left-handed", class_name(weapon)),
            };
            let mut line = measured.line(&model.id, &name);
            let broken = measured.broken(Limits::HELD);
            if !broken.is_empty() {
                line.push_str(&format!("  OVER: {}", broken.join("; ")));
            }
            println!("{line}");
            rows.push((measured.worst_turn_deg, line));
        }
    }
    if rows.is_empty() {
        return Err("no model was played".to_owned());
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(rows.into_iter().take(3).map(|(_, line)| line).collect())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (Some(root), only) = (arguments.first(), arguments.get(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match run(Path::new(root), only.map(String::as_str)) {
        Ok(worst) => {
            println!("\nthe three that turn a bone furthest in a frame:");
            for line in worst {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in model plays the short script (a stand, every pace up and back down,
    /// each change between neighbouring paces, the class's moves, its attacks over the legs
    /// at every pace), each with another weapon class and every second one left-handed: its
    /// poses are finite, every move starts, no bone turns over 40 degrees in a frame, and
    /// no planted foot slides or sinks.
    #[test]
    fn every_model_plays_the_short_script_within_the_limits() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/battle"));
        let database = database(root).expect("the built database loads");
        let classes = database.weapon_classes();
        let models = models(root).expect("the manifest's models read");
        assert!(models.len() >= 16 && classes.len() >= 10);
        let mut broken = Vec::new();
        for (index, model) in models.iter().enumerate() {
            let weapon = Some(classes[index % classes.len()]);
            let handedness = if index % 2 == 0 {
                Handedness::Right
            } else {
                Handedness::Left
            };
            let steps = script(&database, weapon, Form::Short);
            assert!(
                steps
                    .iter()
                    .filter(|step| matches!(step, Step::Play(_)))
                    .count()
                    >= 4,
                "the script plays the class's moves: {steps:?}"
            );
            let measured =
                animate(model, &database, weapon, handedness, &steps).expect("the script plays");
            assert!(measured.frames > 300);
            for what in measured.broken(Limits::HELD) {
                broken.push(format!("{} with {}: {what}", model.id, class_name(weapon)));
            }
        }
        assert!(broken.is_empty(), "{}", broken.join("\n"));
    }

    /// Every built-in model with every weapon class, and with none, stands, goes up through
    /// every pace from the slowest walk to the fastest run and back down (each change between
    /// neighbouring paces, both ways), turns as it walks, then strikes over its legs at every
    /// pace: no bone turns over 40 degrees in a frame, and no planted foot slides or sinks.
    #[test]
    fn every_model_travels_at_every_pace_with_every_weapon() {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/battle"));
        let database = database(root).expect("the built database loads");
        let models = models(root).expect("the manifest's models read");
        let mut weapons: Vec<Option<WeaponClass>> =
            database.weapon_classes().into_iter().map(Some).collect();
        weapons.push(None);
        assert!(models.len() >= 16 && weapons.len() >= 11);
        let (mut broken, mut striking) = (Vec::new(), 0);
        for model in &models {
            for (index, weapon) in weapons.iter().copied().enumerate() {
                let handedness = if index % 2 == 0 {
                    Handedness::Right
                } else {
                    Handedness::Left
                };
                let steps = script(&database, weapon, Form::Travel);
                let travels = |step: &&Step| matches!(step, Step::Travel { pace: Some(_), .. });
                assert!(steps.iter().filter(travels).count() >= 13, "{steps:?}");
                // A class strikes over its legs at each of the six paces, or has no such
                // attack (a wand's are spells).
                let plays = |step: &&Step| matches!(step, Step::Play(_));
                let plays = steps.iter().filter(plays).count();
                assert!(plays == 6 || plays == 0, "{steps:?}");
                striking += usize::from(plays == 6);
                let measured = animate(model, &database, weapon, handedness, &steps)
                    .expect("the script plays");
                for what in measured.broken(Limits::HELD) {
                    broken.push(format!("{} with {}: {what}", model.id, class_name(weapon)));
                }
            }
        }
        assert!(
            striking >= models.len() * 10,
            "{striking} scripts strike over the legs"
        );
        assert!(broken.is_empty(), "{}", broken.join("\n"));
    }
}
