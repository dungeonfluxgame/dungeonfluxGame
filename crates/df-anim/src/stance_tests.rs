//! Every weapon class's standing stance on every built-in model, as the database's machine
//! stands in it, posed on the model's own rig: the arms are where a figure at the ready
//! carries them, and every move starts and ends in that stance.

use std::path::PathBuf;

use df_rig::{Rig, RigProfile, StandardBone, StandardPose, Vec3, WeaponClass};

use crate::body::BodyProportions;
use crate::combat::BodyRest;
use crate::motion_database::{MotionDatabase, MotionFit, MotionMove, WeaponMove};
use crate::procedural_gait_tests::figures;
use crate::state_machine::{ActOutcome, MotionMachine, MotionMachineConfig};
use crate::synth::{Handedness, PaceLevel};

/// A figure's hip height as a share of its height (the preview's sizing).
const HIP_SHARE_OF_HEIGHT: f32 = 0.53;
/// The height a weapon's grip spacing in metres is written for (df-rig's reference height).
const REFERENCE_HEIGHT_M: f32 = 1.75;
const FPS: f32 = 30.0;
/// How far under its shoulder joint a wrist hangs at the least, in arm lengths.
const LEAST_UNDER_SHOULDER: f32 = 0.15;
/// How near straight out sideways an upper arm may point at the most, in degrees.
const LEAST_FROM_SIDEWAYS_DEG: f32 = 30.0;
/// The trunk as the skeleton gives it: an upright oval from the hip joints' middle to the
/// shoulder joints', its half width and half depth as shares of half the shoulder joints'
/// span; and a thigh: a round bar from hip joint to knee, its radius a share of the hip
/// joints' span. A wrist stays this share of its arm's length clear of both (half a fist).
const TRUNK_HALF_WIDTH_SHARE: f32 = 0.85;
const TRUNK_HALF_DEPTH_SHARE: f32 = 0.6;
const THIGH_RADIUS_SHARE: f32 = 0.5;
const WRIST_CLEAR_SHARE: f32 = 0.07;
/// How far the off wrist may stand from where its grip is (the grips' spacing from the
/// weapon wrist, on the line to the off wrist), in arm lengths; and the most of its arm's
/// straight length the off arm reaches that grip with (df-rig's off-hand hold).
const MOST_GRIP_GAP: f32 = 0.3;
const OFF_HAND_REACH_SHARE: f32 = 0.97;
/// The most a bone may turn in one frame, in degrees.
const MOST_STEP_DEG: f32 = 40.0;
/// How near a move's first and last pose are to the stance, in degrees a bone.
const SAME_POSE_DEG: f32 = 0.5;

fn database() -> MotionDatabase {
    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models");
    let index = std::fs::read(models.join("motions.json")).expect("the built index");
    MotionDatabase::load(&index, |file| std::fs::read(models.join(file)).ok())
        .expect("the built database loads")
}

fn machine_of(
    database: &MotionDatabase,
    hip_height_m: f32,
    weapon: Option<WeaponClass>,
    handedness: Handedness,
) -> MotionMachine {
    database
        .machine(
            &BodyProportions::standard(hip_height_m),
            weapon,
            handedness,
            MotionMachineConfig::default(),
        )
        .expect("the database's guard and gaits make a machine")
}

/// One thing wrong with a stance on a frame.
struct Fault {
    what: String,
    /// How far past its limit, in `unit`.
    past: f32,
    unit: &'static str,
}

impl Fault {
    fn new(what: String, past: f32, unit: &'static str) -> Self {
        Self { what, past, unit }
    }
}

/// One arm's joints on a posed rig.
struct Arm {
    shoulder: Vec3,
    elbow: Vec3,
    wrist: Vec3,
    length: f32,
}

/// The joints a stance is judged by, on a posed rig, in the rig's own units.
struct Posed {
    /// The left arm, then the right.
    arms: [Arm; 2],
    /// The hip joints (left, right) and the knees.
    hips: [Vec3; 2],
    knees: [Vec3; 2],
}

impl Posed {
    fn new(rig: &Rig, profile: &RigProfile, pose: &StandardPose) -> Self {
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        profile.pose_locals(rig, pose, &mut locals);
        rig.world_matrices(&locals, &mut worlds);
        let at = |bone: StandardBone| {
            let node = profile.node(bone).expect("the rig has the bone");
            worlds[node].translation()
        };
        let arm = |upper, lower, hand| {
            let (shoulder, elbow, wrist) = (at(upper), at(lower), at(hand));
            Arm {
                shoulder,
                elbow,
                wrist,
                length: (elbow - shoulder).length() + (wrist - elbow).length(),
            }
        };
        Self {
            arms: [
                arm(
                    StandardBone::LeftUpperArm,
                    StandardBone::LeftLowerArm,
                    StandardBone::LeftHand,
                ),
                arm(
                    StandardBone::RightUpperArm,
                    StandardBone::RightLowerArm,
                    StandardBone::RightHand,
                ),
            ],
            hips: [
                at(StandardBone::LeftUpperLeg),
                at(StandardBone::RightUpperLeg),
            ],
            knees: [
                at(StandardBone::LeftLowerLeg),
                at(StandardBone::RightLowerLeg),
            ],
        }
    }

    /// What is wrong with where the arms are (see the file's head), each with its measure.
    fn faults(&self) -> Vec<Fault> {
        let mut faults = Vec::new();
        let [left, right] = &self.arms;
        let between = (left.shoulder + right.shoulder) * 0.5;
        let pelvis = (self.hips[0] + self.hips[1]) * 0.5;
        let half_span = (left.shoulder - right.shoulder).length() / 2.0;
        // The trunk's own frame: up along it, to the figure's left, and the way the chest
        // faces.
        let up = (between - pelvis).normalized().expect("a trunk");
        let leftward = left.shoulder - right.shoulder;
        let leftward = (leftward - up * leftward.dot(up))
            .normalized()
            .expect("shoulders");
        let ahead = leftward.cross(up);
        let sides = [("left", leftward), ("right", -leftward)];
        for (arm, (side, outward)) in self.arms.iter().zip(sides) {
            let under = (arm.shoulder.y - arm.wrist.y) / arm.length;
            if under < LEAST_UNDER_SHOULDER {
                faults.push(Fault::new(
                    format!("the {side} hand is too high by its shoulder"),
                    LEAST_UNDER_SHOULDER - under,
                    "arm lengths",
                ));
            }
            let behind = (arm.wrist - between).dot(ahead) / arm.length;
            if behind < 0.0 {
                faults.push(Fault::new(
                    format!("the {side} hand is behind the chest"),
                    -behind,
                    "arm lengths",
                ));
            }
            let upper = (arm.elbow - arm.shoulder).normalized().expect("an arm");
            let from_sideways = upper.dot(outward).clamp(-1.0, 1.0).acos().to_degrees();
            if from_sideways < LEAST_FROM_SIDEWAYS_DEG {
                faults.push(Fault::new(
                    format!("the {side} upper arm points out sideways"),
                    LEAST_FROM_SIDEWAYS_DEG - from_sideways,
                    "degrees",
                ));
            }
            // Inside the trunk: between the hip joints and the shoulders, within its oval.
            let clear = WRIST_CLEAR_SHARE * arm.length;
            let from_pelvis = arm.wrist - pelvis;
            let along = from_pelvis.dot(up) / (between - pelvis).length();
            let across = from_pelvis.dot(leftward) / (TRUNK_HALF_WIDTH_SHARE * half_span + clear);
            let through = from_pelvis.dot(ahead) / (TRUNK_HALF_DEPTH_SHARE * half_span + clear);
            let oval = (across * across + through * through).sqrt();
            if (0.0..=1.0).contains(&along) && oval < 1.0 {
                faults.push(Fault::new(
                    format!("the {side} hand is in the trunk"),
                    1.0 - oval,
                    "of the way out",
                ));
            }
            let thigh_radius = THIGH_RADIUS_SHARE * (self.hips[0] - self.hips[1]).length();
            for (hip, knee) in self.hips.iter().zip(&self.knees) {
                let bar = *knee - *hip;
                let share = ((arm.wrist - *hip).dot(bar) / bar.dot(bar)).clamp(0.0, 1.0);
                let off = (arm.wrist - (*hip + bar * share)).length();
                if off < thigh_radius + clear {
                    faults.push(Fault::new(
                        format!("the {side} hand is in a thigh"),
                        (thigh_radius + clear - off) / arm.length,
                        "arm lengths",
                    ));
                }
            }
        }
        faults
    }

    /// What is wrong with the hands of a weapon gripped in both, its grips `spacing` apart in
    /// the rig's units, the weapon in the left hand or the right.
    fn grip_faults(&self, spacing: f32, weapon_arm_is_left: bool) -> Vec<Fault> {
        let [left, right] = &self.arms;
        let (weapon, off) = if weapon_arm_is_left {
            (left, right)
        } else {
            (right, left)
        };
        let mut faults = Vec::new();
        let between = off.wrist - weapon.wrist;
        let gap = (between.length() - spacing).abs() / off.length;
        if gap > MOST_GRIP_GAP {
            faults.push(Fault::new(
                "the off hand is far from its grip".to_owned(),
                gap - MOST_GRIP_GAP,
                "arm lengths",
            ));
        }
        let grip = weapon.wrist + between.normalized().expect("two hands") * spacing;
        let reach = (grip - off.shoulder).length() / off.length;
        if reach > OFF_HAND_REACH_SHARE {
            faults.push(Fault::new(
                "the off hand's grip is past its arm's reach".to_owned(),
                reach - OFF_HAND_REACH_SHARE,
                "arm lengths",
            ));
        }
        faults
    }
}

/// Every model of the manifest stands with every weapon class (and with none), every second
/// figure left-handed, through its whole stance: both wrists hang at least 0.15 of an arm's
/// length under their shoulder joints, neither is behind the chest, neither upper arm
/// points within 30 degrees of straight out sideways, neither wrist is inside the trunk or
/// a thigh (as the skeleton gives them), and the hands of a weapon gripped in both stand
/// within reach of its grips.
#[test]
fn every_model_stands_with_every_weapon_class_arms_low_and_in_front() {
    let database = database();
    let mut weapons: Vec<Option<WeaponClass>> = WeaponClass::ALL.into_iter().map(Some).collect();
    weapons.push(None);
    let figures = figures();
    assert!(figures.len() >= 16);
    let mut broken = Vec::new();
    for (index, (id, rig, profile, height_m)) in figures.iter().enumerate() {
        let hip_height_m = height_m * HIP_SHARE_OF_HEIGHT;
        let metres = hip_height_m / profile.hip_height_m();
        for (class, weapon) in weapons.iter().copied().enumerate() {
            let handedness = if (index + class) % 2 == 0 {
                Handedness::Right
            } else {
                Handedness::Left
            };
            let mut machine = machine_of(&database, hip_height_m, weapon, handedness);
            let stance = database
                .answer(
                    weapon,
                    MotionMove::Weapon(WeaponMove::Guard),
                    MotionFit::WholeBody,
                    0,
                )
                .expect("the class's stance");
            let frames = (stance.length_s * FPS).ceil() as usize;
            let mut faults: Vec<Fault> = Vec::new();
            for _ in 0..frames {
                let posed = Posed::new(rig, profile, &machine.advance(1.0 / FPS).pose);
                let mut found = posed.faults();
                let spacing_m = weapon.and_then(WeaponClass::default_secondary_grip_m);
                if let Some(spacing_m) = spacing_m {
                    let spacing = spacing_m.abs() * height_m / REFERENCE_HEIGHT_M / metres;
                    found.extend(posed.grip_faults(spacing, handedness == Handedness::Left));
                }
                // One line a fault, at its worst over the stance.
                for fault in found {
                    match faults.iter_mut().find(|known| known.what == fault.what) {
                        Some(known) => known.past = known.past.max(fault.past),
                        None => faults.push(fault),
                    }
                }
            }
            let named = weapon.map_or("no weapon class", WeaponClass::key);
            for Fault { what, past, unit } in faults {
                broken.push(format!(
                    "{id} with {named} ({handedness:?}): {what}, by {past:.3} {unit}"
                ));
            }
        }
    }
    assert!(
        broken.is_empty(),
        "{} faults:\n{}",
        broken.len(),
        broken.join("\n")
    );
}

/// The most any bone turns between two poses, in degrees, and the bone.
fn step_deg(from: &StandardPose, to: &StandardPose) -> (f32, StandardBone) {
    StandardBone::ALL
        .into_iter()
        .map(|bone| {
            let turned = from.rotation(bone).angle_to(to.rotation(bone));
            (turned.to_degrees(), bone)
        })
        .fold((0.0, StandardBone::Hips), |most, step| {
            if step.0 > most.0 { step } else { most }
        })
}

/// A move starts and ends in the stance of the figure that plays it: for every weapon class
/// (and for none), every move the database answers that starts on guard has the stance's
/// first pose as its own first, and every move that ends on guard as its last, in its whole
/// body form and its overlay.
#[test]
fn every_move_starts_and_ends_in_the_stance_of_the_class_that_plays_it() {
    let database = database();
    let mut weapons: Vec<Option<WeaponClass>> = WeaponClass::ALL.into_iter().map(Some).collect();
    weapons.push(None);
    let mut broken = Vec::new();
    let mut moves = 0;
    for weapon in weapons {
        let guard = MotionMove::Weapon(WeaponMove::Guard);
        let stance = database
            .answer(weapon, guard, MotionFit::WholeBody, 0)
            .expect("the class's stance")
            .clip
            .sample(0.0, false);
        for motion in database.moves(weapon) {
            for fit in [MotionFit::WholeBody, MotionFit::Overlay] {
                let takes = database
                    .answer(weapon, motion, fit, 0)
                    .map_or(0, |answer| answer.takes);
                for variation in 0..takes as u64 {
                    let answer = database
                        .answer(weapon, motion, fit, variation)
                        .expect("the take");
                    if answer.action().is_none() || answer.loops {
                        continue;
                    }
                    moves += 1;
                    let ends = [
                        ("starts", answer.starts, 0.0),
                        ("ends", answer.ends, answer.length_s),
                    ];
                    for (end, rest, at_s) in ends {
                        if rest != BodyRest::Guard {
                            continue;
                        }
                        let (off, bone) = step_deg(&stance, &answer.clip.sample(at_s, false));
                        if off > SAME_POSE_DEG {
                            let named = weapon.map_or("no weapon class", WeaponClass::key);
                            broken.push(format!(
                                "{named}: {} {end} {off:.1} degrees off the stance at {bone:?}",
                                answer.record.id
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(moves > 1000, "{moves} moves");
    assert!(
        broken.is_empty(),
        "{} of {moves} moves:\n{}",
        broken.len(),
        broken.join("\n")
    );
}

/// From its stance a figure of every weapon class starts to walk, stands again and plays
/// each move it has that starts and ends on guard (its class's own and those for any
/// weapon) from a stand, and no bone turns over 40 degrees in a frame through any of those
/// blends.
#[test]
fn the_stance_blends_into_a_walk_and_every_move_within_forty_degrees_a_frame() {
    let database = database();
    let mut broken = Vec::new();
    for weapon in WeaponClass::ALL {
        let mut machine = machine_of(&database, 0.9275, Some(weapon), Handedness::Right);
        let mut last = machine.advance(1.0 / FPS).pose;
        let mut advance = |machine: &mut MotionMachine, for_s: f32, what: &str| {
            for _ in 0..(for_s * FPS).ceil() as usize {
                let pose = machine.advance(1.0 / FPS).pose;
                let (step, bone) = step_deg(&last, &pose);
                if step > MOST_STEP_DEG {
                    broken.push(format!(
                        "{}: {bone:?} turns {step:.1} degrees in a frame ({what})",
                        weapon.key()
                    ));
                }
                last = pose;
            }
        };
        advance(&mut machine, 0.5, "standing");
        machine.set_pace(Some(PaceLevel::Walk2));
        advance(&mut machine, 1.5, "stance to walk");
        machine.set_pace(None);
        advance(&mut machine, 1.5, "walk to stance");
        for motion in database.moves(Some(weapon)) {
            let Ok(answer) = database.answer(Some(weapon), motion, MotionFit::WholeBody, 0) else {
                continue;
            };
            let stands = answer.starts == BodyRest::Guard && answer.ends == BodyRest::Guard;
            if !stands || answer.action().is_none() || answer.loops {
                continue;
            }
            let length_s = answer.length_s;
            assert_eq!(machine.play(&database, motion, 0), Ok(ActOutcome::Started));
            advance(&mut machine, length_s + 0.6, &motion.key());
        }
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}
