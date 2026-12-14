use df_rig::{StandardBone, StandardPose, Transform, Vec3, WeaponClass};

use crate::body::BodyProportions;
use crate::combat::{BodyRest, CombatCatalog, CombatGroup, CombatMove, HitDirection};
use crate::foot_placement::{FootPlacementConfig, FootPlacementEngine, FootPlacementFrame};
use crate::foot_placement_tests::maren;
use crate::ragdoll::{
    RagdollBackend, RagdollBody, RagdollMode, RagdollPoint, RagdollPose, RagdollReflex,
    RagdollSetup, RagdollSolver, create_ragdoll,
};
use crate::recovery::RagdollRecovery;
use crate::retime::WeightClass;
use crate::state_machine::{
    ActOutcome, ActionBody, MotionEvent, MotionFrame, MotionMachine, MotionMachineConfig,
};
use crate::synth::{AnimKind, Handedness, LocomotionStyle, SynthRequest, synthesize};
use crate::terrain::FlatSurface;

/// A 1.75 m figure's hip height, and the frame rate the machine is stepped at.
const HIP_HEIGHT_M: f32 = 0.9275;
const FPS: f32 = 60.0;
/// The most a bone may turn in a frame. The fastest synthesized move's own step is 17.4
/// degrees (a jab), and a move cut short carries its speed into the next; a cut between two
/// unrelated poses shows tens of degrees to a half turn.
const STEP_LIMIT_DEG: f32 = 26.0;
/// The furthest the hips may move in a frame, in hip heights. A fall's own step is 0.07, and
/// a move cut short mid-air blends on from there; a cut from standing to lying shows 0.9.
const TRAVEL_STEP_LIMIT: f32 = 0.11;
const LEGS: [StandardBone; 6] = [
    StandardBone::LeftUpperLeg,
    StandardBone::LeftLowerLeg,
    StandardBone::LeftFoot,
    StandardBone::RightUpperLeg,
    StandardBone::RightLowerLeg,
    StandardBone::RightFoot,
];

fn catalog(weapon: WeaponClass) -> CombatCatalog {
    CombatCatalog::synthesized(weapon, Handedness::Right, WeightClass::Medium)
        .expect("the catalog synthesizes")
}

/// A machine standing in `catalog`'s guard that walks and sprints by the synthesizer's gaits.
fn machine(catalog: &CombatCatalog) -> MotionMachine {
    let gait = |style| {
        synthesize(&SynthRequest::new(AnimKind::Locomotion(style)))
            .expect("the gait synthesizes")
            .clip
    };
    MotionMachine::new(
        catalog.stand().clone(),
        vec![gait(LocomotionStyle::Walk), gait(LocomotionStyle::Sprint)],
        HIP_HEIGHT_M,
        MotionMachineConfig::default(),
    )
    .expect("the guard and gaits make a machine")
}

/// The most any of `bones` turns between `a` and `b`, in degrees.
fn most_turn_deg(a: &StandardPose, b: &StandardPose, bones: &[StandardBone]) -> f32 {
    bones
        .iter()
        .map(|&bone| a.rotation(bone).angle_to(b.rotation(bone)).to_degrees())
        .fold(0.0, f32::max)
}

/// The most any bone turns, and the furthest the hips move (hip heights), from one of `poses`
/// to the next.
fn most_steps(poses: &[StandardPose]) -> (f32, f32) {
    poses.windows(2).fold((0.0, 0.0), |(turn, travel), pair| {
        (
            f32::max(turn, most_turn_deg(&pair[0], &pair[1], &StandardBone::ALL)),
            f32::max(
                travel,
                (pair[1].hips_travel() - pair[0].hips_travel()).length(),
            ),
        )
    })
}

/// A figure under test: its machine, a twin that travels the same but never acts, every frame
/// of both, and how the body rests now.
#[derive(Clone)]
struct Figure<'a> {
    catalog: &'a CombatCatalog,
    machine: MotionMachine,
    twin: MotionMachine,
    frames: Vec<MotionFrame>,
    twin_frames: Vec<MotionFrame>,
    rest: BodyRest,
}

impl<'a> Figure<'a> {
    fn new(catalog: &'a CombatCatalog) -> Self {
        let machine = machine(catalog);
        Self {
            catalog,
            twin: machine.clone(),
            machine,
            frames: Vec::new(),
            twin_frames: Vec::new(),
            rest: BodyRest::Guard,
        }
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds * FPS).round() as usize {
            self.frames.push(self.machine.advance(1.0 / FPS));
            self.twin_frames.push(self.twin.advance(1.0 / FPS));
        }
    }

    fn set_speed(&mut self, speed_m_s: f32) {
        self.machine.set_speed(speed_m_s);
        self.twin.set_speed(speed_m_s);
    }

    fn duration_s(&self, combat_move: CombatMove) -> f32 {
        self.catalog.action(combat_move).clip.duration_s()
    }

    fn act(&mut self, combat_move: CombatMove) -> ActOutcome {
        let outcome = self.machine.act(self.catalog.action(combat_move).clone());
        if outcome == ActOutcome::Started {
            self.rest = combat_move.ends();
        }
        outcome
    }

    /// Brings the body to `rest` the way a fight does: a get-up from the ground, a fall to it.
    fn bring_to(&mut self, rest: BodyRest) {
        if self.rest == rest {
            return;
        }
        if self.rest != BodyRest::Guard {
            self.get_up();
        }
        let fall = match rest {
            BodyRest::Guard => return,
            BodyRest::FaceDown => CombatMove::DeathCollapse,
            BodyRest::FaceUp => CombatMove::Knockdown,
        };
        // A state forced on a standing body ends before it falls.
        self.machine.release_hold();
        assert_eq!(self.act(fall), ActOutcome::Started, "{fall:?}");
        self.run(self.duration_s(fall) + 0.2);
    }

    /// Gets the body up from the ground, or lets go of whatever holds it on its feet.
    fn get_up(&mut self) {
        let get_up = match self.rest {
            BodyRest::Guard => {
                self.machine.release_hold();
                return;
            }
            BodyRest::FaceDown => CombatMove::GetUpFromFront,
            BodyRest::FaceUp => CombatMove::GetUpFromBack,
        };
        assert_eq!(self.act(get_up), ActOutcome::Started, "{get_up:?}");
        self.run(self.duration_s(get_up) + 0.1);
    }

    /// Plays `combat_move` from where the body is, first bringing it to where the move starts:
    /// a one-shot or a fall for its length, a state for a little over a second.
    fn play(&mut self, combat_move: CombatMove) {
        self.bring_to(combat_move.starts());
        if self.rest == BodyRest::Guard {
            self.machine.release_hold();
        }
        assert_eq!(
            self.act(combat_move),
            ActOutcome::Started,
            "{combat_move:?}"
        );
        if combat_move.loops() {
            self.run(1.2);
        } else {
            self.run(self.duration_s(combat_move) + 0.05);
        }
    }

    /// Ends whatever plays, gets the body up, and waits for the blends to finish.
    fn finish(&mut self) {
        self.get_up();
        self.run(1.0);
    }

    fn poses(&self) -> Vec<StandardPose> {
        self.frames.iter().map(|frame| frame.pose.clone()).collect()
    }

    /// Checks that no frame popped and that the figure is back in its plain travel.
    fn assert_smooth_and_back(&self, context: &str) {
        let (turn, travel) = most_steps(&self.poses());
        assert!(
            turn <= STEP_LIMIT_DEG,
            "{context}: a bone turns {turn:.1} degrees in a frame"
        );
        assert!(
            travel <= TRAVEL_STEP_LIMIT,
            "{context}: the hips move {travel:.3} hip heights in a frame"
        );
        let (last, plain) = (
            self.frames.last().expect("frames"),
            self.twin_frames.last().expect("frames"),
        );
        assert!(last.action.is_none(), "{context}: {:?}", last.action);
        let off = most_turn_deg(&last.pose, &plain.pose, &StandardBone::ALL);
        let apart = (last.pose.hips_travel() - plain.pose.hips_travel()).length();
        assert!(
            off < 1.0 && apart < 0.01,
            "{context}: {off:.1} degrees and {apart:.3} hip heights from the plain travel"
        );
    }
}

/// The catalog lists every move once under a unique id; the tiers put actions under defences
/// under reactions under going down; every standing one-shot starts and ends in one and the
/// same guard pose, the stance's; every lying start is its fall's last pose; and every strike,
/// shot and spell reports when it lands.
#[test]
fn the_catalog_lists_every_move_with_its_rules() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let mut ids: Vec<String> = CombatMove::ALL.iter().map(|listed| listed.id()).collect();
    for (index, listed) in CombatMove::ALL.into_iter().enumerate() {
        assert_eq!(catalog.action(listed).id, listed.id());
        assert_eq!(CombatMove::from_id(&listed.id()), Some(listed));
        assert_eq!(CombatMove::ALL[index], listed);
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), CombatMove::ALL.len());
    for direction in HitDirection::ALL {
        assert!(CombatMove::ALL.contains(&CombatMove::Flinch(direction)));
        assert!(CombatMove::ALL.contains(&CombatMove::Stagger(direction)));
    }
    let tier = |combat_move: CombatMove| combat_move.tier();
    assert!(tier(CombatMove::Slash) < tier(CombatMove::Parry));
    assert_eq!(tier(CombatMove::Slash), tier(CombatMove::Heal));
    assert_eq!(tier(CombatMove::Slash), tier(CombatMove::DrinkPotion));
    assert!(tier(CombatMove::Parry) < tier(CombatMove::Flinch(HitDirection::Front)));
    assert!(tier(CombatMove::Stunned) < tier(CombatMove::Knockdown));
    assert_eq!(tier(CombatMove::Knockdown), tier(CombatMove::GetUpFromBack));

    // The guard is the pose the standing one-shots share; the stance sways about it.
    let guard = catalog.action(CombatMove::Slash).clip.sample(0.0, false);
    let stance_off = most_turn_deg(
        &catalog.stand().sample(0.0, true),
        &guard,
        &StandardBone::ALL,
    );
    assert!(
        stance_off < 6.0,
        "the stance is {stance_off:.1} degrees off the guard"
    );
    let fall_end = |fall: CombatMove| {
        let clip = &catalog.action(fall).clip;
        clip.sample(clip.duration_s(), false)
    };
    for listed in CombatMove::ALL {
        let action = catalog.action(listed);
        let (first, last) = (
            action.clip.sample(0.0, false),
            action.clip.sample(action.clip.duration_s(), false),
        );
        let start = match listed.starts() {
            BodyRest::Guard => guard.clone(),
            BodyRest::FaceDown => fall_end(CombatMove::DeathCollapse),
            BodyRest::FaceUp => fall_end(CombatMove::Knockdown),
        };
        if !listed.loops() {
            let off = most_turn_deg(&first, &start, &StandardBone::ALL);
            assert!(off < 0.5, "{listed:?} starts {off:.1} degrees off");
            if listed.ends() == BodyRest::Guard {
                let off = most_turn_deg(&last, &guard, &StandardBone::ALL);
                let apart = (last.hips_travel() - guard.hips_travel()).length();
                assert!(
                    off < 0.5 && apart < 0.01,
                    "{listed:?} ends {off:.1} degrees, {apart:.3} off the guard"
                );
            }
        }
        assert_eq!(action.looped, listed.loops(), "{listed:?}");
        assert_eq!(action.hold, listed.loops() || listed.holds(), "{listed:?}");
        assert_eq!(
            listed.recovery().is_some(),
            listed.ends() != BodyRest::Guard
        );
        let strikes =
            matches!(listed.group(), CombatGroup::Attack | CombatGroup::Spell) && !listed.loops();
        if strikes {
            let release_s = action.release_s.expect("a strike or spell lands");
            assert!(
                release_s > 0.1 && release_s < action.clip.duration_s() - 0.1,
                "{listed:?} lands at {release_s}"
            );
        }
    }
}

/// An imported clip takes a move's place and keeps the move's rules.
#[test]
fn an_imported_clip_keeps_its_moves_rules() {
    let mut catalog = catalog(WeaponClass::OneHandedBlade);
    let imported = catalog.action(CombatMove::Victory).clip.clone();
    catalog.set_imported(CombatMove::Knockdown, imported.clone(), Some(0.5));
    let action = catalog.action(CombatMove::Knockdown);
    assert_eq!(action.clip, imported);
    assert_eq!(action.id, "knockdown");
    assert_eq!(action.priority, CombatMove::Knockdown.tier());
    assert_eq!(action.body, ActionBody::OffFeet);
    assert!(action.hold && !action.looped);
    assert_eq!(action.release_s, Some(0.5));
}

/// Every move starts from a stand, a walk and a run without a pop, plays, and leaves the
/// figure back in its plain travel. A move that takes only the upper body leaves a moving
/// figure's legs in their gait throughout; a move off the feet says so on every frame.
#[test]
fn every_move_plays_from_a_stand_a_walk_and_a_run() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let speeds = machine(&catalog).gait_speeds_m_s();
    for speed_m_s in [0.0, speeds[0], speeds[1]] {
        let mut warm = Figure::new(&catalog);
        warm.set_speed(speed_m_s);
        warm.run(1.5);
        for listed in CombatMove::ALL {
            let context = format!("{listed:?} at {speed_m_s:.1} m/s");
            let mut figure = warm.clone();
            let off_feet = listed.body() == ActionBody::OffFeet;
            if off_feet {
                // A body that goes down stops travelling.
                figure.set_speed(0.0);
            }
            let from = figure.frames.len();
            figure.play(listed);
            let to = figure.frames.len();
            figure.finish();
            if off_feet {
                figure.set_speed(speed_m_s);
                figure.run(1.5);
                assert!(
                    figure.frames[(from + to) / 2].off_feet,
                    "{context}: not flagged off its feet"
                );
            }
            figure.assert_smooth_and_back(&context);
            if speed_m_s > 0.0 && listed.body() == ActionBody::UpperBodyWhenMoving {
                let legs = (from..to)
                    .map(|frame| {
                        most_turn_deg(
                            &figure.frames[frame].pose,
                            &figure.twin_frames[frame].pose,
                            &LEGS,
                        )
                    })
                    .fold(0.0, f32::max);
                assert!(
                    legs < 1.0,
                    "{context}: the legs left the gait by {legs:.1} degrees"
                );
                assert!(figure.frames[from..to].iter().all(|frame| !frame.off_feet));
            }
        }
    }
}

/// Every move chains into every other: the second asked as the first ends (through the get-up
/// or the fall that lies between where one ends and the other starts), with no pop anywhere
/// and the figure back in its guard at the end.
#[test]
fn every_move_chains_into_every_other() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    std::thread::scope(|scope| {
        for first in CombatMove::ALL {
            let catalog = &catalog;
            scope.spawn(move || {
                let mut after_first = Figure::new(catalog);
                after_first.run(0.5);
                after_first.play(first);
                for second in CombatMove::ALL {
                    let mut figure = after_first.clone();
                    figure.play(second);
                    figure.finish();
                    figure.assert_smooth_and_back(&format!("{first:?} then {second:?}"));
                }
            });
        }
    });
}

/// A second move asked in the middle of a first follows the tiers: a higher one cuts in, the
/// same one waits for the first's key moment (and cuts in after it), a lower one is refused;
/// whichever plays, nothing pops and the figure ends in its guard.
#[test]
fn a_move_asked_mid_move_follows_the_tiers_without_a_pop() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    std::thread::scope(|scope| {
        for first in CombatMove::ALL {
            let catalog = &catalog;
            scope.spawn(move || {
                let mut before = Figure::new(catalog);
                before.run(0.5);
                before.bring_to(first.starts());
                for share in [0.15, 0.6] {
                    let mut during = before.clone();
                    assert_eq!(during.act(first), ActOutcome::Started);
                    let first_action = catalog.action(first);
                    let asked_s = share * first_action.clip.duration_s();
                    during.run(asked_s);
                    let released = first_action
                        .release_s
                        .is_none_or(|release_s| asked_s >= release_s);
                    for second in CombatMove::ALL {
                        if second.starts() != first.starts() {
                            continue;
                        }
                        let context = format!("{second:?} at {share} of {first:?}");
                        let mut figure = during.clone();
                        let expected = if second.tier() > first.tier()
                            || (second.tier() == first.tier() && released)
                        {
                            ActOutcome::Started
                        } else if second.tier() == first.tier() {
                            ActOutcome::Queued
                        } else {
                            ActOutcome::Refused
                        };
                        // A move that waits must start where the playing one ends.
                        if expected == ActOutcome::Queued && second.starts() != first.ends() {
                            continue;
                        }
                        assert_eq!(figure.act(second), expected, "{context}");
                        // Long enough for the first to end and a waiting second to play.
                        figure.run(first_action.clip.duration_s() + figure.duration_s(second));
                        if expected == ActOutcome::Refused {
                            figure.rest = first.ends();
                        } else {
                            figure.rest = second.ends();
                        }
                        figure.finish();
                        figure.assert_smooth_and_back(&context);
                    }
                }
            });
        }
    });
}

/// A hit lands on every move at any time: a flinch or a stagger cuts into anything a figure
/// does on its feet and a knockdown into anything at all (a roll once it has landed), without
/// a pop; a body on the ground or getting up does not flinch, and is not knocked down twice.
#[test]
fn a_hit_interrupts_every_move_at_any_time() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let hits = [
        CombatMove::Flinch(HitDirection::Front),
        CombatMove::Stagger(HitDirection::Left),
        CombatMove::Knockdown,
    ];
    std::thread::scope(|scope| {
        for struck in CombatMove::ALL {
            let catalog = &catalog;
            scope.spawn(move || {
                let mut before = Figure::new(catalog);
                before.run(0.5);
                before.bring_to(struck.starts());
                for share in [0.1, 0.35, 0.6, 0.85] {
                    for hit in hits {
                        if hit == CombatMove::Knockdown && struck.ends() != BodyRest::Guard {
                            continue;
                        }
                        let context = format!("{hit:?} at {share} of {struck:?}");
                        let mut figure = before.clone();
                        assert_eq!(figure.act(struck), ActOutcome::Started);
                        figure.run(share * figure.duration_s(struck));
                        let on_feet = struck.group() != CombatGroup::Down;
                        let lands = on_feet || hit == CombatMove::Knockdown;
                        let outcome = figure.act(hit);
                        if !lands {
                            assert_eq!(outcome, ActOutcome::Refused, "{context}");
                            figure.rest = struck.ends();
                        } else if struck == CombatMove::RollDodge && hit.tier() == struck.tier() {
                            // A roll takes a hit once it is back on its feet.
                            let landed = share * figure.duration_s(struck)
                                >= catalog.action(struck).release_s.expect("a roll lands");
                            let expected = if landed {
                                ActOutcome::Started
                            } else {
                                ActOutcome::Queued
                            };
                            assert_eq!(outcome, expected, "{context}");
                        } else {
                            assert_eq!(outcome, ActOutcome::Started, "{context}");
                            assert!(
                                figure.machine.action() == Some(hit.id().as_str()),
                                "{context}: the hit did not cut in"
                            );
                        }
                        figure.run(figure.duration_s(struck) + figure.duration_s(hit));
                        figure.finish();
                        figure.assert_smooth_and_back(&context);
                    }
                }
            });
        }
    });
}

/// Down and up again, both ways round: knocked onto the back, lying, up from the back; a fall
/// onto the face, lying, crawling, up from the front. The body goes to the ground and stays
/// there, flagged off its feet, each step starts where the last ended, and it ends in guard.
#[test]
fn a_figure_goes_down_lies_and_gets_up_both_ways_round() {
    let catalog = catalog(WeaponClass::TwoHandedBlade);
    let body = BodyProportions::standard(1.0);
    for steps in [
        vec![
            CombatMove::Knockdown,
            CombatMove::SupineHold,
            CombatMove::GetUpFromBack,
        ],
        vec![
            CombatMove::DeathCollapse,
            CombatMove::ProneHold,
            CombatMove::ProneCrawl,
            CombatMove::GetUpFromFront,
        ],
    ] {
        let mut figure = Figure::new(&catalog);
        figure.run(0.5);
        for (index, step) in steps.iter().copied().enumerate() {
            let from = figure.frames.len();
            assert_eq!(figure.act(step), ActOutcome::Started, "{step:?}");
            figure.run(figure.duration_s(step).max(1.5) + 0.3);
            let frames = &figure.frames[from..];
            let lying = step.ends() != BodyRest::Guard;
            let last = frames.last().expect("frames");
            assert_eq!(last.off_feet, lying, "{step:?}");
            if index > 0 {
                assert!(frames[0].off_feet, "{step:?}");
            }
            let joints = body.joint_positions(&last.pose);
            let head = joints[StandardBone::Head.index()].y;
            assert_eq!(head < 0.45, lying, "{step:?}: the head ends {head:.2} up");
            if lying {
                // Lying flat: hips, chest and head all near the ground.
                for bone in [StandardBone::Hips, StandardBone::Chest] {
                    let height = joints[bone.index()].y;
                    assert!(height < 0.3, "{step:?}: {bone:?} lies {height:.2} up");
                }
            }
        }
        figure.rest = BodyRest::Guard;
        figure.finish();
        figure.assert_smooth_and_back(&format!("{steps:?}"));
        let started: Vec<String> = figure
            .frames
            .iter()
            .flat_map(|frame| frame.events.clone())
            .filter_map(|event| match event {
                MotionEvent::ActionStarted { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        let asked: Vec<String> = steps.iter().map(|step| step.id()).collect();
        assert_eq!(started, asked);
    }
}

/// A standing figure's planted feet stay where they are through every move it plays on its
/// feet: with the feet placed on the ground from the machine's phases, a foot the machine
/// reports planted does not slide across the ground (a foot that moves steps: it lifts).
#[test]
fn planted_feet_do_not_slide_through_standing_moves() {
    let (rig, profile) = maren();
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let terrain = FlatSurface { height_y_m: 0.0 };
    let placed = Transform::IDENTITY.matrix();
    let ankles = [
        profile.node(StandardBone::LeftFoot).expect("a left ankle"),
        profile
            .node(StandardBone::RightFoot)
            .expect("a right ankle"),
    ];
    for listed in CombatMove::ALL {
        if listed.body() == ActionBody::OffFeet {
            continue;
        }
        let mut machine = machine(&catalog);
        let mut engine = FootPlacementEngine::new(FootPlacementConfig::default());
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        let mut held: [Option<Vec3>; 2] = [None, None];
        let mut slide_m = 0.0_f32;
        let seconds = 0.5 + catalog.action(listed).clip.duration_s().min(2.5) + 1.2;
        for frame in 0..(seconds * FPS) as usize {
            if frame == (0.5 * FPS) as usize {
                assert_eq!(
                    machine.act(catalog.action(listed).clone()),
                    ActOutcome::Started
                );
            }
            if frame == ((seconds - 1.2) * FPS) as usize {
                machine.release_hold();
            }
            let out = machine.advance(1.0 / FPS);
            let report = engine.solve(
                FootPlacementFrame {
                    rig: &rig,
                    profile: &profile,
                    pose: &out.pose,
                    figure_placed: placed,
                    terrain: &terrain,
                    phases: out.phases,
                    dt_s: 1.0 / FPS,
                    stride_scale: 1.0,
                    off_feet: false,
                },
                &mut locals,
                &mut worlds,
            );
            for (side, planted) in [report.left.planted, report.right.planted]
                .into_iter()
                .enumerate()
            {
                let at = worlds[ankles[side]].translation();
                match (planted, held[side]) {
                    (true, Some(anchor)) => {
                        let slid = Vec3::new(at.x - anchor.x, 0.0, at.z - anchor.z);
                        slide_m = slide_m.max(slid.length());
                    }
                    (true, None) => held[side] = Some(at),
                    (false, _) => held[side] = None,
                }
            }
        }
        assert!(
            slide_m < 0.015,
            "{listed:?}: a planted foot slid {:.1} cm",
            slide_m * 100.0
        );
    }
}

/// A two-handed weapon stays in both hands: through every move made with the weapon, the off
/// hand stays as far from the main hand as it is in the guard.
#[test]
fn two_handed_weapons_keep_the_off_hand_on_the_grip() {
    let body = BodyProportions::standard(HIP_HEIGHT_M);
    let hands_apart = |pose: &StandardPose| {
        let joints = body.joint_positions(pose);
        (joints[StandardBone::LeftHand.index()] - joints[StandardBone::RightHand.index()]).length()
    };
    for weapon in [
        WeaponClass::TwoHandedBlade,
        WeaponClass::TwoHandedHafted,
        WeaponClass::Polearm,
        WeaponClass::Staff,
    ] {
        let catalog = catalog(weapon);
        // The weapon's own grip spacing, for this figure's size.
        let grip_m = weapon
            .default_secondary_grip_m()
            .expect("a two-handed weapon")
            .abs()
            * HIP_HEIGHT_M
            / 0.95;
        let guard_m = hands_apart(&catalog.stand().sample(0.0, true));
        assert!(
            (guard_m - grip_m).abs() < 0.01,
            "{weapon:?}: the guard holds the hands {guard_m:.2} m apart, the grip {grip_m:.2}"
        );
        for with_weapon in [
            CombatMove::Slash,
            CombatMove::OverheadStrike,
            CombatMove::Thrust,
            CombatMove::TwoHandedSwing,
            CombatMove::OpportunityStrike,
            CombatMove::Parry,
            CombatMove::TwoHandParry,
            CombatMove::Brace,
            CombatMove::Flinch(HitDirection::Front),
        ] {
            let mut figure = Figure::new(&catalog);
            figure.run(0.3);
            figure.play(with_weapon);
            figure.finish();
            let (mut least, mut most) = (f32::MAX, 0.0_f32);
            for frame in &figure.frames {
                let apart = hands_apart(&frame.pose);
                least = least.min(apart);
                most = most.max(apart);
            }
            assert!(
                least > grip_m - 0.08 && most < grip_m + 0.08,
                "{weapon:?} {with_weapon:?}: the hands go from {least:.2} to {most:.2} m apart \
                 against the grip's {grip_m:.2}"
            );
        }
    }
}

/// A ragdoll that takes over from `figure`'s last two frames, pushed by `impulse_ns` at the
/// chest.
fn take_over(
    figure: &Figure<'_>,
    terrain: &FlatSurface,
    impulse_ns: Vec3,
) -> Box<dyn RagdollSolver> {
    let body = BodyProportions::standard(HIP_HEIGHT_M);
    let placed = Transform::IDENTITY.matrix();
    let frames = &figure.frames[figure.frames.len() - 2..];
    let previous = RagdollPose::from_standard_pose(&frames[0].pose, &body, &placed);
    let now = RagdollPose::from_standard_pose(&frames[1].pose, &body, &placed);
    let mut solver = create_ragdoll(
        RagdollBackend::Rapier,
        &RagdollSetup {
            pose: &now,
            previous: Some(&previous),
            frame_s: 1.0 / FPS,
            mode: RagdollMode::Knockback,
            terrain,
            reflex: RagdollReflex::Off,
        },
    )
    .expect("the ragdoll builds");
    solver.apply_impulse(RagdollBody::Chest, impulse_ns);
    solver
}

/// Any move hands over to the ragdoll with the speed it had: taken over mid-move (each move
/// at a different point of its length), the ragdoll starts in the machine's pose, and each of
/// its bodies starts moving as the animation moved it.
#[test]
fn every_move_hands_over_to_the_ragdoll_with_its_velocity() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let terrain = FlatSurface { height_y_m: 0.0 };
    let body = BodyProportions::standard(HIP_HEIGHT_M);
    let placed = Transform::IDENTITY.matrix();
    let checked = [
        (RagdollBody::Hips, RagdollPoint::Hips),
        (RagdollBody::Chest, RagdollPoint::Chest),
        (RagdollBody::RightLowerArm, RagdollPoint::RightElbow),
        (RagdollBody::LeftLowerLeg, RagdollPoint::LeftKnee),
    ];
    let mut fastest_m_s = 0.0_f32;
    for (index, listed) in CombatMove::ALL.into_iter().enumerate() {
        {
            let share = [0.2, 0.5, 0.8][index % 3];
            let mut figure = Figure::new(&catalog);
            figure.run(0.3);
            figure.bring_to(listed.starts());
            assert_eq!(figure.act(listed), ActOutcome::Started);
            figure.run(share * figure.duration_s(listed));
            let solver = take_over(&figure, &terrain, Vec3::ZERO);
            let frames = &figure.frames[figure.frames.len() - 2..];
            let before = RagdollPose::from_standard_pose(&frames[0].pose, &body, &placed);
            let now = RagdollPose::from_standard_pose(&frames[1].pose, &body, &placed);
            // The ragdoll stands the body clear of the ground; its shape is the pose's.
            let lift = solver.point(RagdollPoint::Hips) - now.point(RagdollPoint::Hips);
            assert!(
                (0.0..0.2).contains(&lift.y) && lift.x.hypot(lift.z) < 0.01,
                "{listed:?} at {share}: the ragdoll starts {lift:?} off the pose"
            );
            for point in RagdollPoint::ALL {
                let off = (solver.point(point) - now.point(point) - lift).length();
                assert!(
                    off < 0.01,
                    "{listed:?} at {share}: the ragdoll's {point:?} starts {off:.3} m off"
                );
            }
            for (ragdoll_body, point) in checked {
                let (from, to) = ragdoll_body.endpoints();
                let middle = |pose: &RagdollPose| (pose.point(from) + pose.point(to)) * 0.5;
                let animated = (middle(&now) - middle(&before)) * FPS;
                let physical = solver.body_velocity(ragdoll_body);
                fastest_m_s = fastest_m_s.max(animated.length());
                assert!(
                    (physical - animated).length() < 0.25 + 0.25 * animated.length(),
                    "{listed:?} at {share}: {ragdoll_body:?} ({point:?}) starts at \
                     {physical:?} m/s against the animation's {animated:?}"
                );
            }
        }
    }
    assert!(
        fastest_m_s > 2.0,
        "the moves only reach {fastest_m_s:.1} m/s: the check is vacuous"
    );
}

/// A ragdoll's resting body gets up: whichever way it came to rest, the recovery picks the
/// get-up that starts lying that way, lines the figure up under the body, and the get-up
/// starts from the resting pose and brings the body to the guard without a pop.
#[test]
fn a_settled_ragdoll_blends_into_the_matching_get_up_and_back_to_guard() {
    let catalog = catalog(WeaponClass::OneHandedBlade);
    let terrain = FlatSurface { height_y_m: 0.0 };
    let body = BodyProportions::standard(1.0);
    let mut seen = Vec::new();
    for (struck, share, impulse_ns) in [
        (CombatMove::Slash, 0.5, Vec3::new(0.0, 5.0, -90.0)),
        (CombatMove::Thrust, 0.5, Vec3::new(0.0, 5.0, 90.0)),
        (CombatMove::Knockdown, 0.4, Vec3::new(0.0, 0.0, -40.0)),
        (CombatMove::RollDodge, 0.4, Vec3::new(-60.0, 0.0, 0.0)),
    ] {
        let context = format!("{struck:?} pushed {impulse_ns:?}");
        let mut figure = Figure::new(&catalog);
        figure.run(0.3);
        assert_eq!(figure.act(struck), ActOutcome::Started);
        figure.run(share * figure.duration_s(struck));
        let mut solver = take_over(&figure, &terrain, impulse_ns);
        let mut physical = vec![figure.frames.last().expect("frames").pose.clone()];
        for _ in 0..(12.0 * FPS) as usize {
            solver.step(1.0 / FPS);
            physical.push(solver.to_standard_pose());
            if solver.is_settled() {
                break;
            }
        }
        assert!(
            solver.is_settled(),
            "{context}: the body never came to rest"
        );
        let settled = solver.to_standard_pose();
        let recovery = RagdollRecovery::plan(&settled, &catalog);
        seen.push(recovery.get_up);

        // The plan moves and turns the figure, not the body: seen from the new origin, every
        // joint is where the ragdoll left it.
        let turn = df_rig::Quat::from_axis_angle(Vec3::UP, recovery.heading_rad);
        let (was, is) = (
            body.joint_positions(&settled),
            body.joint_positions(&recovery.pose),
        );
        for bone in StandardBone::ALL {
            let back = turn.rotate(is[bone.index()]) + recovery.origin;
            let moved = (back - was[bone.index()]).length();
            assert!(moved < 0.01, "{context}: {bone:?} moved {moved:.3}");
        }
        // The get-up starts lying as the body lies: the same way up, the trunk along the
        // same line, the hips over the same spot.
        let get_up = catalog.action(recovery.get_up);
        let lying = get_up.clip.sample(0.0, false);
        let lying_joints = body.joint_positions(&lying);
        let trunk = |joints: &[Vec3]| {
            let along = joints[StandardBone::Neck.index()] - joints[StandardBone::Hips.index()];
            Vec3::new(along.x, 0.0, along.z)
                .normalized()
                .expect("a lying trunk")
        };
        let aligned = trunk(&is).dot(trunk(&lying_joints));
        assert!(
            aligned > 0.95,
            "{context}: the trunks line up only {aligned:.2}"
        );
        let hips_apart = is[StandardBone::Hips.index()] - lying_joints[StandardBone::Hips.index()];
        assert!(
            Vec3::new(hips_apart.x, 0.0, hips_apart.z).length() < 0.01,
            "{context}: the hips lie {hips_apart:?} from the get-up's"
        );

        // Up from there: no pop from the resting pose through the get-up, and the guard at
        // the end.
        let mut machine = machine(&catalog);
        machine.act_from_pose(get_up.clone(), &recovery.pose);
        let mut poses = vec![recovery.pose.clone()];
        let mut off_feet = Vec::new();
        for _ in 0..((get_up.clip.duration_s() + 1.0) * FPS) as usize {
            let frame = machine.advance(1.0 / FPS);
            off_feet.push(frame.off_feet);
            poses.push(frame.pose);
        }
        let (turn_deg, travel) = most_steps(&poses);
        assert!(
            turn_deg <= STEP_LIMIT_DEG && travel <= TRAVEL_STEP_LIMIT,
            "{context}: getting up steps {turn_deg:.1} degrees, {travel:.3} hip heights"
        );
        assert!(off_feet[0] && !off_feet[off_feet.len() - 1]);
        let guard = catalog.stand().sample(0.0, true);
        let last = poses.last().expect("poses");
        let off = most_turn_deg(last, &guard, &StandardBone::ALL);
        assert!(off < 6.0, "{context}: ends {off:.1} degrees off the guard");
        let head = body.joint_positions(last)[StandardBone::Head.index()].y;
        assert!(
            head > 1.4,
            "{context}: the head ends {head:.2} hip heights up"
        );
    }
    assert!(
        seen.contains(&CombatMove::GetUpFromBack) && seen.contains(&CombatMove::GetUpFromFront),
        "the bodies only came to rest one way up: {seen:?}"
    );
}
