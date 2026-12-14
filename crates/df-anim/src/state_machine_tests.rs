use std::path::PathBuf;

use df_rig::{StandardBone, StandardClip, StandardPose};

use crate::foot_placement::FootPhases;
use crate::state_machine::{
    ActOutcome, ActionBody, MotionAction, MotionEvent, MotionFrame, MotionMachine,
    MotionMachineConfig, TravelState,
};

/// A 1.75 m figure's hip height, and the frame rate the machine is stepped at.
const HIP_HEIGHT_M: f32 = 0.9275;
const FPS: f32 = 60.0;
const LEGS: [StandardBone; 6] = [
    StandardBone::LeftUpperLeg,
    StandardBone::LeftLowerLeg,
    StandardBone::LeftFoot,
    StandardBone::RightUpperLeg,
    StandardBone::RightLowerLeg,
    StandardBone::RightFoot,
];
const ARMS: [StandardBone; 4] = [
    StandardBone::LeftUpperArm,
    StandardBone::LeftLowerArm,
    StandardBone::RightUpperArm,
    StandardBone::RightLowerArm,
];

fn clip(id: &str) -> StandardClip {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../assets/battle/models/clips/{id}.clip.json"));
    StandardClip::from_json(&std::fs::read(path).expect("a clip")).expect("the clip reads")
}

fn machine() -> MotionMachine {
    MotionMachine::new(
        clip("combat_idle"),
        vec![clip("run"), clip("walk")],
        HIP_HEIGHT_M,
        MotionMachineConfig::default(),
    )
    .expect("the battle's idle, walk and run make a machine")
}

/// Steps `machine` for `seconds` and returns every frame.
fn run(machine: &mut MotionMachine, seconds: f32) -> Vec<MotionFrame> {
    (0..(seconds * FPS).round() as usize)
        .map(|_| machine.advance(1.0 / FPS))
        .collect()
}

/// The most any of `bones` turns between `a` and `b`, in degrees.
fn most_turn_deg(a: &StandardPose, b: &StandardPose, bones: &[StandardBone]) -> f32 {
    bones
        .iter()
        .map(|&bone| a.rotation(bone).angle_to(b.rotation(bone)).to_degrees())
        .fold(0.0, f32::max)
}

/// The most any bone turns from one frame to the next, in degrees.
fn most_step_deg(frames: &[MotionFrame]) -> f32 {
    frames
        .windows(2)
        .map(|pair| most_turn_deg(&pair[0].pose, &pair[1].pose, &StandardBone::ALL))
        .fold(0.0, f32::max)
}

/// The most any bone turns in a frame of clip `id` played once on its own.
fn clip_step_deg(id: &str) -> f32 {
    let clip = clip(id);
    let poses: Vec<StandardPose> = (0..=(clip.duration_s() * FPS) as usize)
        .map(|frame| clip.sample(frame as f32 / FPS, false))
        .collect();
    poses
        .windows(2)
        .map(|pair| most_turn_deg(&pair[0], &pair[1], &StandardBone::ALL))
        .fold(0.0, f32::max)
}

/// The most any bone turns in a frame of the machine travelling steadily at `speed_m_s`.
fn steady_step_deg(speed_m_s: f32) -> f32 {
    let mut machine = machine();
    machine.set_speed(speed_m_s);
    run(&mut machine, 3.0);
    most_step_deg(&run(&mut machine, 3.0))
}

fn events(frames: &[MotionFrame]) -> Vec<MotionEvent> {
    frames
        .iter()
        .flat_map(|frame| frame.events.clone())
        .collect()
}

fn attack() -> MotionAction {
    MotionAction::new("attack", clip("attack")).with_release_s(0.7)
}

/// The asked speed names the travel: stand, then walk, then run, and back, each change once
/// (no chatter at a threshold), with the walk slower than the run.
#[test]
fn speed_moves_the_travel_through_stand_walk_and_run() {
    let mut machine = machine();
    let speeds = machine.gait_speeds_m_s();
    let (walk, run_speed) = (speeds[0], speeds[1]);
    assert!(walk > 0.5 && run_speed > 2.0 * walk, "{speeds:?}");
    let mut frames = run(&mut machine, 0.5);
    assert_eq!(machine.travel(), TravelState::Stand);
    for speed in [walk, run_speed, walk, 0.0] {
        machine.set_speed(speed);
        frames.extend(run(&mut machine, 2.0));
    }
    let travel = |from, to| MotionEvent::Travel { from, to };
    assert_eq!(
        events(&frames),
        [
            travel(TravelState::Stand, TravelState::Walk),
            travel(TravelState::Walk, TravelState::Run),
            travel(TravelState::Run, TravelState::Walk),
            travel(TravelState::Walk, TravelState::Stand),
        ]
    );
    assert!(frames.last().unwrap().speed_m_s == 0.0);
}

/// A speed held at a threshold does not flip the travel back and forth.
/// A negative speed walks backward: no faster than the walk, the stride played back, so the
/// poses are the forward walk's in reverse and the figure never runs.
#[test]
fn a_negative_speed_walks_backward_on_the_walk_played_back() {
    let walk_m_s = machine().gait_speeds_m_s()[0];
    let mut forward = machine();
    forward.set_speed(walk_m_s);
    let ahead = run(&mut forward, 3.0);
    let mut backward = machine();
    backward.set_speed(-50.0);
    assert!(backward.asked_to_travel());
    let back = run(&mut backward, 3.0);
    let last = &back[back.len() - 1];
    assert!(
        (last.speed_m_s + walk_m_s).abs() < 1e-4,
        "{}",
        last.speed_m_s
    );
    assert_eq!(last.travel, TravelState::Walk);
    assert!(back.iter().all(|frame| frame.travel != TravelState::Run));
    // The same speeds, the other way; the stride turns back as far as it turned on.
    for (back, ahead) in back.iter().zip(&ahead) {
        assert!((back.speed_m_s + ahead.speed_m_s).abs() < 1e-5);
        let turned = (back.stride_phase + ahead.stride_phase).rem_euclid(1.0);
        assert!(turned.min(1.0 - turned) < 1e-3, "{turned}");
    }
    // At the walk the backward stride is the forward one read the other way: the pose a
    // phase gives is the same.
    let at = |frames: &[MotionFrame], phase: f32| {
        frames[frames.len() - 60..]
            .iter()
            .min_by(|a, b| {
                let off = |frame: &MotionFrame| (frame.stride_phase - phase).abs();
                off(a).total_cmp(&off(b))
            })
            .cloned()
            .expect("a frame")
    };
    let (ours, theirs) = (at(&back, 0.3), at(&ahead, 0.3));
    assert!((ours.stride_phase - theirs.stride_phase).abs() < 0.03);
    assert!(most_turn_deg(&ours.pose, &theirs.pose, &LEGS) < 8.0);
    assert!(most_step_deg(&back) < 40.0, "{}", most_step_deg(&back));
    // Stopped, it stands; turned about to go forward it passes through the stand.
    backward.set_speed(walk_m_s);
    let turned = run(&mut backward, 3.0);
    assert!(
        turned
            .iter()
            .any(|frame| frame.travel == TravelState::Stand)
    );
    assert!((turned[turned.len() - 1].speed_m_s - walk_m_s).abs() < 1e-4);
    assert!(most_step_deg(&turned) < 40.0, "{}", most_step_deg(&turned));
}

#[test]
fn a_speed_at_a_threshold_does_not_chatter() {
    let mut machine = machine();
    let speeds = machine.gait_speeds_m_s();
    let threshold = 0.5 * (speeds[0] + speeds[1]);
    let mut frames = Vec::new();
    for frame in 0..600 {
        // Wobbling 5 % either side of the walk-to-run threshold.
        machine.set_speed(threshold * (1.0 + 0.05 * (frame as f32 * 0.7).sin()));
        frames.push(machine.advance(1.0 / FPS));
    }
    let changes = events(&frames).len();
    assert!(changes <= 2, "{changes} changes of travel");
}

/// Speeding up from a walk to a run and stopping from a run cross-blend: no bone turns
/// faster between frames than in the walk or the run itself, and the stride never jumps.
#[test]
fn travel_changes_cross_blend_without_a_pop() {
    let mut machine = machine();
    let speeds = machine.gait_speeds_m_s();
    let steady = steady_step_deg(speeds[0]).max(steady_step_deg(speeds[1]));
    let mut frames = Vec::new();
    for speed in [speeds[0], speeds[1], 0.0, speeds[1], speeds[0]] {
        machine.set_speed(speed);
        frames.extend(run(&mut machine, 1.5));
    }
    let blended = most_step_deg(&frames);
    assert!(
        blended <= steady * 1.1,
        "a blend turns a bone {blended:.1} degrees a frame, the gaits {steady:.1}"
    );
    for pair in frames.windows(2) {
        let stride = (pair[1].stride_phase - pair[0].stride_phase).rem_euclid(1.0);
        assert!(stride < 0.1, "the stride jumped {stride}");
    }
}

/// Run and attack: the strike plays on the arms while the legs keep running exactly as they
/// would without it, and the figure is back in its plain run afterwards.
#[test]
fn an_attack_on_the_run_leaves_the_legs_running() {
    let mut machine = machine();
    let speeds = machine.gait_speeds_m_s();
    machine.set_speed(speeds[1]);
    run(&mut machine, 2.0);
    let mut plain = machine.clone();
    assert_eq!(machine.act(attack()), ActOutcome::Started);
    let duration_s = clip("attack").duration_s();
    let struck = run(&mut machine, duration_s + 1.0);
    let ran = run(&mut plain, duration_s + 1.0);
    let during = (0.5 * duration_s * FPS) as usize;
    let status = struck[during].action.as_ref().expect("the attack plays");
    assert!(status.lower_body_share < 0.01, "{status:?}");
    let (mut legs, mut arms) = (0.0_f32, 0.0_f32);
    for (struck, ran) in struck.iter().zip(&ran).take((duration_s * FPS) as usize) {
        legs = legs.max(most_turn_deg(&struck.pose, &ran.pose, &LEGS));
        arms = arms.max(most_turn_deg(&struck.pose, &ran.pose, &ARMS));
    }
    assert!(legs < 1.0, "the legs left the run by {legs:.1} degrees");
    assert!(arms > 30.0, "the arms struck only {arms:.1} degrees");
    let (last, plain_last) = (struck.last().unwrap(), ran.last().unwrap());
    assert!(last.action.is_none());
    let back = most_turn_deg(&last.pose, &plain_last.pose, &StandardBone::ALL);
    assert!(
        back < 1.0,
        "{back:.1} degrees from the plain run afterwards"
    );
    assert_eq!(
        events(&struck),
        [
            MotionEvent::ActionStarted {
                id: "attack".to_owned(),
                interrupted: None
            },
            MotionEvent::ActionReleased {
                id: "attack".to_owned()
            },
            MotionEvent::ActionEnded {
                id: "attack".to_owned()
            },
        ]
    );
    // Entering and leaving the strike mid-run does not pop either.
    let own = most_step_deg(&ran).max(clip_step_deg("attack"));
    let struck_step = most_step_deg(&struck);
    assert!(
        struck_step <= own * 1.2,
        "{struck_step:.1} degrees a frame against the run's and the strike's own {own:.1}"
    );
}

/// A standing attack takes the whole body; stopping mid-swing hands the legs to the strike
/// as the figure slows; a whole-body action takes the legs at any speed.
#[test]
fn an_action_takes_the_legs_as_the_figure_stands() {
    let mut machine = machine();
    machine.act(attack());
    let standing = run(&mut machine, 0.3);
    assert_eq!(
        standing
            .last()
            .unwrap()
            .action
            .as_ref()
            .unwrap()
            .lower_body_share,
        1.0
    );

    let mut machine = self::machine();
    let run_speed = machine.gait_speeds_m_s()[1];
    machine.set_speed(run_speed);
    run(&mut machine, 2.0);
    machine.act(attack());
    machine.set_speed(0.0);
    let shares: Vec<f32> = run(&mut machine, 1.0)
        .iter()
        .filter_map(|frame| frame.action.as_ref().map(|action| action.lower_body_share))
        .collect();
    assert!(
        shares[0] < 0.01 && *shares.last().unwrap() > 0.99,
        "{shares:?}"
    );
    assert!(shares.windows(2).all(|pair| pair[1] >= pair[0] - 1e-6));

    let mut machine = self::machine();
    machine.set_speed(run_speed);
    run(&mut machine, 2.0);
    machine.act(
        MotionAction::new("fall", clip("dying_backwards"))
            .with_body(ActionBody::WholeBody)
            .with_priority(9)
            .held(),
    );
    let falling = run(&mut machine, 0.2);
    assert_eq!(
        falling
            .last()
            .unwrap()
            .action
            .as_ref()
            .unwrap()
            .lower_body_share,
        1.0
    );
}

/// After an action that moved a standing figure's feet, each foot in turn is let go to step
/// back under it; an action on the run leaves the feet to the gait.
#[test]
fn the_feet_step_back_after_a_standing_action() {
    let mut machine = machine();
    machine.act(attack());
    run(&mut machine, clip("attack").duration_s() - 0.05);
    let after = run(&mut machine, 1.0);
    let swings = |left: bool| {
        after
            .iter()
            .filter(|frame| frame.action.is_none())
            .filter(|frame| {
                let foot = if left {
                    frame.phases.left
                } else {
                    frame.phases.right
                };
                !foot.is_stance()
            })
            .count()
    };
    let step = (MotionMachineConfig::default().settle_step_s * FPS) as usize;
    assert!(swings(true).abs_diff(step) <= 1, "left {}", swings(true));
    assert!(swings(false).abs_diff(step) <= 1, "right {}", swings(false));
    assert!(
        after
            .iter()
            .all(|frame| frame.phases.left.is_stance() || frame.phases.right.is_stance())
    );
    assert_eq!(after.last().unwrap().phases, FootPhases::STANDING);
}

/// Which action wins: the same priority waits its turn until the blow has landed and then
/// chains; a lower one is refused; a higher one interrupts; a held one stays until let go.
#[test]
fn actions_queue_chain_interrupt_and_hold_by_priority() {
    let mut machine = machine();
    assert_eq!(machine.act(attack()), ActOutcome::Started);
    run(&mut machine, 0.2);
    let thrust = MotionAction::new("thrust", clip("sword_thrust")).with_release_s(0.5);
    assert_eq!(machine.act(thrust.clone()), ActOutcome::Queued);
    let frames = run(&mut machine, clip("attack").duration_s());
    assert_eq!(machine.action(), Some("thrust"), "{:?}", events(&frames));

    // Past its release, the same priority chains at once.
    run(&mut machine, 0.6);
    assert_eq!(machine.act(attack()), ActOutcome::Started);
    assert_eq!(machine.action(), Some("attack"));

    let hurt = MotionAction::new("hurt", clip("hit_reaction")).with_priority(2);
    assert_eq!(machine.act(hurt), ActOutcome::Started);
    assert_eq!(machine.act(thrust), ActOutcome::Refused);
    let frames = run(&mut machine, 0.1);
    assert!(events(&frames).contains(&MotionEvent::ActionStarted {
        id: "hurt".to_owned(),
        interrupted: Some("attack".to_owned()),
    }));

    let fall = MotionAction::new("fall", clip("dying_backwards"))
        .with_body(ActionBody::WholeBody)
        .with_priority(9)
        .held();
    assert_eq!(machine.act(fall), ActOutcome::Started);
    run(&mut machine, clip("dying_backwards").duration_s() + 2.0);
    assert_eq!(machine.action(), Some("fall"));
    machine.release_hold();
    let frames = run(&mut machine, 1.0);
    assert_eq!(machine.action(), None);
    assert!(events(&frames).contains(&MotionEvent::ActionEnded {
        id: "fall".to_owned()
    }));
}

/// An interrupt mid-swing and the start of a strike at a stand are inertialized: no bone
/// turns faster on the frames the action changes than in the clips themselves.
#[test]
fn action_changes_do_not_pop() {
    let mut machine = machine();
    let mut frames = run(&mut machine, 0.5);
    machine.act(attack());
    frames.extend(run(&mut machine, 0.4));
    machine.act(MotionAction::new("hurt", clip("hit_reaction")).with_priority(2));
    frames.extend(run(&mut machine, 1.5));
    let own = clip_step_deg("attack").max(clip_step_deg("hit_reaction"));
    let step = most_step_deg(&frames);
    assert!(
        step <= own * 1.2,
        "a bone turned {step:.1} degrees in one frame, the clips' own most is {own:.1}"
    );
}
