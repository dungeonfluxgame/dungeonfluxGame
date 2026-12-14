use std::collections::BTreeMap;
use std::path::PathBuf;

use df_rig::{
    Convention, Conventions, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose,
    WeaponClass,
};

use crate::animator::{Animator, FigureInput, Pace, Role, StateChange, release_ms};
use crate::figures::Pose;
use crate::models::{AnimState, ModelManifest, MotionDriver};
use crate::motion_driver::{
    CueMoment, EngineCue, MotionDriverKind, MotionLibrary, MotionLog, MotionMiss, fit_cue,
    motion_entry,
};
use crate::wire::{MotionCueView, VfxPhase};

#[test]
fn versatile_combat_cues_follow_the_equipped_hands() {
    use crate::motion_driver::fit_grip_class;
    for (base, both) in [
        (WeaponClass::OneHandedHafted, WeaponClass::TwoHandedHafted),
        (WeaponClass::OneHandedBlade, WeaponClass::TwoHandedBlade),
    ] {
        for motion in ["parry", "strike_left_to_right", "heavy", "thrust"] {
            let mut swing = cue(1, motion, Some(base.key()));
            fit_grip_class(&mut swing, base);
            assert_eq!(swing.weapon_class.as_deref(), Some(base.key()));
            fit_grip_class(&mut swing, both);
            assert_eq!(swing.weapon_class.as_deref(), Some(both.key()));
        }
        let mut throw = cue(2, "overhand_throw", Some(base.key()));
        fit_grip_class(&mut throw, both);
        assert_eq!(throw.weapon_class.as_deref(), Some(base.key()));
    }
}

#[test]
fn a_carried_guard_balances_the_stride_without_turning_the_hips() {
    use StandardBone::*;
    use df_rig::{Quat, Vec3};
    for direction in [-1., 1.] {
        let mut pose = StandardPose::REST;
        let axis = Vec3::new(1., 0., 0.);
        pose.turn(LeftUpperLeg, Quat::from_axis_angle(axis, -0.5 * direction));
        pose.turn(RightUpperLeg, Quat::from_axis_angle(axis, 0.5 * direction));
        let start = pose.clone();
        crate::animator::balance_stride(&mut pose, 0., 1.4);
        assert_eq!(pose, start);
        crate::animator::balance_stride(&mut pose, 3., 1.4);
        for bone in [Hips, LeftUpperLeg, RightUpperLeg, LeftFoot, RightFoot] {
            assert_eq!(pose.rotation(bone), start.rotation(bone));
        }
        let turn = pose.rotation(Spine) * pose.rotation(Chest);
        assert!(turn.rotate(-axis).z * direction > 0.08);
        assert!(turn.rotate(Vec3::UP).z > 0.08);
    }
}

/// One frame of the page, in milliseconds.
pub(crate) const FRAME_MS: f64 = 1000.0 / 30.0;
/// A square of the battlefield, in metres (5 ft).
const SQUARE_M: f32 = 1.524;

#[test]
fn a_waiting_bow_lifts_on_the_table_clock_without_starting_or_duplicating_the_take() {
    let mut fixture = Fixture::new();
    let mut actor = fixture.driven(Some(WeaponClass::Bow));
    let moment = CueMoment {
        at_ms: 1000.,
        now_ms: 0.,
        role: Some(Role::Actor),
        fallback: Some((AnimState::Ranged, 33)),
        act_release_ms: Some(1000.),
    };
    let fitted = fixture.fitted(&cue(5, "loose", Some("bow")), &moment);
    let start = fitted.at_ms;
    actor.cue(fitted);
    assert!(actor.waiting_draw(&fixture.manifest, 999.).is_none());
    let (seq, share, drawn) = actor.waiting_draw(&fixture.manifest, 1340.).unwrap();
    assert_eq!(seq, 33);
    assert!(drawn && share > 0.35 && share < 0.65, "{share}");
    assert!(actor.waiting_draw(&fixture.manifest, start - 1.).unwrap().1 > 0.97);
    assert!(actor.cued_move().is_none());
    actor.update(
        &fixture.manifest,
        &fixture.clips,
        &input(Pose::Standing, None),
        start,
    );
    assert!(actor.waiting_draw(&fixture.manifest, start).is_none());
    assert_eq!(actor.action_sequence(), 33);
    assert_eq!(actor.cued_move(), Some("loose"));
}

pub(crate) fn models_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

/// A rigged figure of the shipped models with the manifest's clips, and the motion database as
/// the page has it at first: its index, no clip in.
pub(crate) struct Fixture {
    pub(crate) manifest: ModelManifest,
    pub(crate) clips: BTreeMap<String, StandardClip>,
    pub(crate) bind: StandardPose,
    hip_height_m: f32,
    library: MotionLibrary,
    fetched: Vec<String>,
    /// The figure's model as its file has it, its bones, their names, and its drawn height.
    pub(crate) model: RiggedModel,
    pub(crate) profile: RigProfile,
    pub(crate) convention: Convention,
    pub(crate) height_m: f32,
}

impl Fixture {
    pub(crate) fn fall_library() -> MotionLibrary {
        let mut fixture = Self::new();
        let files = fixture.library.startup_files();
        assert!(fixture.fetch(MotionMiss::NotLoaded(files)));
        fixture.library
    }

    pub(crate) fn new() -> Self {
        Self::for_character(None)
    }

    pub(crate) fn for_character(name: Option<&str>) -> Self {
        let folder = models_folder();
        let manifest: ModelManifest =
            serde_json::from_slice(&std::fs::read(folder.join("manifest.json")).expect("manifest"))
                .expect("the manifest parses");
        manifest.validate().expect("the manifest is whole");
        let clips = manifest
            .clips
            .iter()
            .map(|(id, entry)| {
                let bytes = std::fs::read(folder.join(&entry.file)).expect("a clip file");
                (id.clone(), StandardClip::from_json(&bytes).expect("a clip"))
            })
            .collect();
        let conventions = Conventions::from_json(
            &std::fs::read(folder.join(&manifest.skeletons)).expect("table"),
        )
        .expect("the conventions read");
        let (model, profile, convention, height_m, scale) = manifest
            .characters
            .iter()
            .filter(|(key, _)| name.is_none_or(|name| key.as_str() == name))
            .find_map(|(_, entry)| {
                let model =
                    RiggedModel::from_glb(&std::fs::read(folder.join(&entry.model)).ok()?).ok()?;
                let convention = conventions.get(&entry.convention).ok()?;
                let profile = RigProfile::new(&model.rig, convention).ok()?;
                let footing = crate::animator::footing(&model, &profile);
                let height_m = entry.height_m()?;
                Some((
                    model,
                    profile,
                    convention.clone(),
                    height_m,
                    height_m / footing.height,
                ))
            })
            .expect("a shipped model reads");
        let motions = manifest
            .motions
            .as_ref()
            .expect("the manifest names a database");
        assert_eq!(
            motions.driver,
            MotionDriver::Engine,
            "the engine is the default"
        );
        let index = std::fs::read(folder.join(&motions.index)).expect("the index");
        Self {
            bind: profile.bind_pose().clone(),
            hip_height_m: profile.hip_height_m() * scale,
            library: MotionLibrary::from_index(&index).expect("the index reads"),
            fetched: Vec::new(),
            manifest,
            clips,
            model,
            profile,
            convention,
            height_m,
        }
    }

    /// Fetches what `miss` names, as the page does, and says whether it fetched anything.
    fn fetch(&mut self, miss: MotionMiss) -> bool {
        let MotionMiss::NotLoaded(files) = miss else {
            panic!("unplayable: {miss:?}");
        };
        assert!(!files.is_empty(), "a miss names its files");
        for file in files {
            let bytes = std::fs::read(models_folder().join(&file.file)).expect("a database clip");
            self.library
                .insert(&file.id, &bytes)
                .expect("the clip is taken");
            self.fetched.push(file.file);
        }
        true
    }

    /// A figure holding a weapon of `weapon`, driven by its machine, standing since time 0.
    pub(crate) fn driven(&mut self, weapon: Option<WeaponClass>) -> Animator {
        let mut animator = Animator::new(&self.manifest, 0.0);
        animator.attach_engine(self.machine(weapon), weapon, SQUARE_M);
        animator
    }

    /// The figure's machine for a weapon of `weapon`, its clips fetched on the way.
    fn machine(&mut self, weapon: Option<WeaponClass>) -> df_anim::MotionMachine {
        loop {
            match self.library.machine(self.hip_height_m, weapon) {
                Ok(machine) => return machine,
                Err(miss) => self.fetch(miss),
            };
        }
    }

    /// `cue` fitted to `moment`, its clips fetched on the way.
    pub(crate) fn fitted(&mut self, cue: &MotionCueView, moment: &CueMoment) -> EngineCue {
        loop {
            match self.library.resolve(cue) {
                Ok(resolved) => return fit_cue(cue, resolved, moment),
                Err(miss) => self.fetch(miss),
            };
        }
    }
}

pub(crate) fn cue(id: u64, motion: &str, class: Option<&str>) -> MotionCueView {
    MotionCueView {
        id,
        actor: "hero".to_owned(),
        motion: Some(motion.to_owned()),
        weapon_class: class.map(str::to_owned),
        clip: None,
        variation: 0,
        looped: false,
        stop: false,
        delay_ms: 0,
        duration_ms: 0,
        release_ms: None,
        target: None,
    }
}

pub(crate) fn input(pose: Pose, moving: Option<Pace>) -> FigureInput {
    FigureInput {
        pose,
        moving,
        flash: 0.0,
        heading: 0.0,
    }
}

/// What a run of frames showed.
#[derive(Default)]
struct Run {
    poses: Vec<(f64, StandardPose)>,
    changes: Vec<StateChange>,
    log: Vec<MotionLog>,
    states: Vec<AnimState>,
    moves: Vec<Option<String>>,
}

impl Run {
    /// Plays `animator` frame by frame from `from_ms` to `to_ms`.
    fn play(
        &mut self,
        fixture: &Fixture,
        animator: &mut Animator,
        figure: &FigureInput,
        (from_ms, to_ms): (f64, f64),
    ) {
        let mut now_ms = from_ms;
        while now_ms <= to_ms {
            self.changes
                .extend(animator.update(&fixture.manifest, &fixture.clips, figure, now_ms));
            self.log.extend(animator.take_motion_log());
            self.states.push(animator.state());
            self.moves.push(animator.cued_move().map(str::to_owned));
            self.poses
                .push((now_ms, animator.pose(&fixture.clips, &fixture.bind, now_ms)));
            now_ms += FRAME_MS;
        }
    }

    /// The largest turn of any bone between two frames next to each other, in degrees.
    fn largest_frame_turn_deg(&self) -> (f32, f64) {
        self.poses
            .windows(2)
            .map(|pair| (turn_deg(&pair[0].1, &pair[1].1), pair[1].0))
            .fold(
                (0.0, 0.0),
                |most, turn| if turn.0 > most.0 { turn } else { most },
            )
    }

    fn logged(&self, phase: VfxPhase) -> Vec<&MotionLog> {
        self.log.iter().filter(|log| log.phase == phase).collect()
    }
}

/// The largest angle between the same bone of two poses, in degrees.
fn turn_deg(one: &StandardPose, other: &StandardPose) -> f32 {
    StandardBone::ALL
        .into_iter()
        .map(|bone| {
            one.rotation(bone)
                .angle_to(other.rotation(bone))
                .to_degrees()
        })
        .fold(0.0, f32::max)
}

#[test]
fn idle_variants_keep_contacts_and_release_the_guard_before_action() {
    use df_rig::StandardBone::*;
    let mut fixture = Fixture::new();
    for class in [WeaponClass::Dagger, WeaponClass::TwoHandedHafted] {
        let mut animator = fixture.driven(Some(class));
        animator.settle_loaded_guard();
        let base = animator.pose(&fixture.clips, &fixture.bind, 100.);
        let mut left = base.clone();
        let mut right = base.clone();
        animator.idle_balance(&mut left, 0., 100., true);
        animator.idle_balance(&mut right, 2000., 100., true);
        assert!(left.rotation(Chest).angle_to(right.rotation(Chest)) > 0.08);
        for bone in [Hips, LeftFoot, RightFoot, LeftHand, RightHand] {
            assert_eq!(left.rotation(bone), base.rotation(bone));
            assert_eq!(right.rotation(bone), base.rotation(bone));
        }
        for t in [133., 166., 199., 232.] {
            let mut release = base.clone();
            animator.idle_balance(&mut release, 0., t, false);
            if t == 232. {
                assert_eq!(release, base);
            }
        }
    }
}

#[test]
fn a_late_guard_owns_the_grips_even_when_the_clock_is_frozen() {
    let mut fixture = Fixture::new();
    for class in [WeaponClass::Staff, WeaponClass::OneHandedBlade] {
        let mut animator = fixture.driven(Some(class));
        let mut pose = animator.pose(&fixture.clips, &fixture.bind, 0.);
        animator.carry_arms(&mut pose, false, false, None, 0.);
        assert!(!animator.arms_by_hold());
        animator.settle_loaded_guard();
        assert!(animator.arms_by_hold());
        let staff = class == WeaponClass::Staff;
        animator.carry_arms(&mut pose, staff, !staff, None, 0.);
        assert!(animator.carry_weights().0 > 0.99);
        assert_eq!(animator.engine_speed_m_s(), 0.);
        assert_eq!(animator.cued_move(), None);
    }
}

#[test]
fn a_cued_strike_plays_through_the_machine_once_and_returns_to_the_stance() {
    let mut fixture = Fixture::new();
    let blade = Some(WeaponClass::OneHandedBlade);
    let mut animator = fixture.driven(blade);
    let standing = input(Pose::Standing, None);
    let mut run = Run::default();
    run.play(&fixture, &mut animator, &standing, (0.0, 1000.0));
    assert!(
        (animator.engine_share() - 1.0).abs() < 1e-6,
        "the machine has the figure"
    );
    let stance = run.poses.last().expect("a frame").1.clone();
    // The strike replaces the melee act of the line, at the act's own moment.
    let act_release_ms = release_ms(&fixture.manifest, AnimState::Melee);
    let moment = CueMoment {
        at_ms: 1200.0,
        now_ms: 1000.0,
        role: Some(Role::Actor),
        fallback: Some((AnimState::Melee, 7)),
        act_release_ms: Some(act_release_ms),
    };
    let fitted = fixture.fitted(
        &cue(1, "strike_right_to_left", Some("one_handed_blade")),
        &moment,
    );
    // It is never slowed, hurried a quarter at most, and starts no sooner than its act.
    let fit = fitted.fit;
    assert!((1.0..=1.25).contains(&fit.rate), "paced {}", fit.rate);
    assert!(fit.start_ms >= 0.0 && fit.late_ms >= 0.0);
    assert!(
        fit.rate == 1.0 || fit.start_ms < 1e-3,
        "a hurried move does not wait"
    );
    let starts_ms = fitted.at_ms;
    assert!((starts_ms - (1200.0 + fit.start_ms)).abs() < 1e-6);
    let length_ms = fitted.duration_ms;
    animator.cue(fitted);
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (1000.0 + FRAME_MS, starts_ms + length_ms + 1500.0),
    );
    // It played, as the database's move, and the pose left the stance for it.
    let starts = run.logged(VfxPhase::Start);
    assert_eq!(starts.len(), 1, "one start: {:?}", run.log);
    assert_eq!(starts[0].key, "strike_right_to_left");
    assert_eq!(starts[0].driver, MotionDriverKind::Engine);
    assert!(
        (starts[0].at_ms - starts_ms).abs() <= FRAME_MS,
        "it starts at its moment"
    );
    let ends = run.logged(VfxPhase::End);
    assert_eq!(ends.len(), 1, "one end: {:?}", run.log);
    assert_eq!(ends[0].why, "finished");
    assert!(
        (ends[0].duration_ms - length_ms).abs() <= 3.0 * FRAME_MS,
        "{:?}",
        ends[0]
    );
    let furthest = run
        .poses
        .iter()
        .filter(|(at_ms, _)| (starts_ms..starts_ms + length_ms).contains(at_ms))
        .map(|(_, pose)| turn_deg(pose, &stance))
        .fold(0.0, f32::max);
    assert!(
        furthest > 30.0,
        "the strike moves the body {furthest} degrees from the stance"
    );
    // The table kept the act's state once, for the weapon and the camera: nothing acted twice.
    let acted = run
        .changes
        .iter()
        .filter(|change| change.to == AnimState::Melee)
        .count();
    assert_eq!(acted, 1, "{:?}", run.changes);
    // The table's act keeps the feed's clock, so what reads its release keeps its moment.
    let act = run
        .changes
        .iter()
        .find(|change| change.to == AnimState::Melee)
        .expect("the act");
    assert_eq!(act.at_ms, 1200.0);
    assert!(run.states.contains(&AnimState::Melee));
    assert_eq!(animator.state(), AnimState::Idle);
    assert_eq!(animator.cued_move(), None);
    // It is back in the stance, and no bone snapped on the way in or out.
    let last = &run.poses.last().expect("a frame").1;
    assert!(
        turn_deg(last, &stance) < 15.0,
        "{} degrees off the stance",
        turn_deg(last, &stance)
    );
    let (turn, at_ms) = run.largest_frame_turn_deg();
    assert!(
        turn <= 40.0,
        "a bone turns {turn} degrees in one frame at {at_ms} ms"
    );
    // The page's log line names the move, the take, the driver and why.
    let entry = motion_entry("hero", starts[0]);
    assert_eq!(entry.recipe, "motion:hero:strike_right_to_left");
    assert_eq!(
        entry.part,
        format!(
            "cue:1/take:0/driver:engine/why:cued/rate:{:.2}/start:{}/late:{}",
            fit.rate,
            fit.start_ms.round() as i64,
            fit.late_ms.round() as i64
        )
    );
    // The page fetched the figure's stance, gaits and class moves and the cue's clip: a small
    // part of the database.
    assert!(
        fixture.fetched.len() < 40,
        "{} files fetched",
        fixture.fetched.len()
    );
}

#[test]
fn a_move_keeps_its_pace_and_starts_so_its_release_meets_the_act_s_and_a_defence_the_blow() {
    let mut fixture = Fixture::new();
    let strike = cue(1, "strike_right_to_left", Some("one_handed_blade"));
    let resolved = loop {
        match fixture.library.resolve(&strike) {
            Ok(resolved) => break resolved,
            Err(miss) => fixture.fetch(miss),
        };
    };
    let release_ms = resolved.release_ms.expect("a strike has a release");
    let moment = |role, act_release_ms| CueMoment {
        at_ms: 5000.0,
        now_ms: 1000.0,
        role,
        fallback: None,
        act_release_ms,
    };
    let actor = |act_release_ms: f64| {
        fit_cue(
            &strike,
            resolved.clone(),
            &moment(Some(Role::Actor), Some(act_release_ms)),
        )
    };
    // A move whose release comes before the act's waits, then plays at its own pace: the
    // release falls on the act's, and the move is no longer than the database made it.
    for later in [1.25, 2.0, 5.0] {
        let act_ms = release_ms * later;
        let waited = actor(act_ms);
        assert_eq!(waited.standing.rate, 1.0);
        assert_eq!(waited.moving.rate, 1.0);
        assert!((waited.at_ms + release_ms - (5000.0 + act_ms)).abs() < 1e-3);
        assert!((waited.duration_ms - resolved.length_ms).abs() < 1e-3);
        assert_eq!(waited.act_at_ms, 5000.0);
        assert!((waited.fit.start_ms - (act_ms - release_ms)).abs() < 1e-3);
        assert_eq!((waited.fit.rate, waited.fit.late_ms), (1.0, 0.0));
    }
    // A move whose release comes a little after the act's starts at once and is hurried to it.
    let mild = actor(release_ms / 1.1);
    assert!((mild.at_ms - 5000.0).abs() < 1e-3);
    assert!((mild.standing.rate - 1.1).abs() < 1e-3);
    assert!(mild.fit.late_ms < 1e-3 && mild.fit.start_ms < 1e-3);
    // One far after it is hurried no more than a quarter; the rest is lateness, and logged.
    let prepared = actor(release_ms / 2.0);
    let far = fit_cue(
        &strike,
        resolved.clone(),
        &CueMoment {
            now_ms: 5000.0,
            ..moment(Some(Role::Actor), Some(release_ms / 2.0))
        },
    );
    let lead = far.fit.late_ms.min(120.0);
    assert!(lead > 0.0);
    assert!((prepared.at_ms - (far.at_ms - lead)).abs() < 1e-3);
    assert!((prepared.fit.late_ms + lead - far.fit.late_ms).abs() < 1e-3);
    assert_eq!(far.at_ms, 5000.0);
    assert_eq!(far.standing.rate, 1.25);
    assert!((far.duration_ms - resolved.length_ms / 1.25).abs() < 1e-3);
    assert!((far.fit.late_ms - (release_ms / 1.25 - release_ms / 2.0)).abs() < 1e-3);
    let log = MotionLog {
        fit: Some(far.fit),
        ..MotionLog::clips(9, "strike_right_to_left", 0, 5000.0, "cued")
    };
    assert_eq!(
        motion_entry("hero", &log).part,
        format!(
            "cue:9/take:0/driver:clips/why:cued/rate:1.25/start:0/late:{}",
            far.fit.late_ms.round() as i64
        )
    );
    // The bow's loose releases a quarter second in: against an act that releases after a
    // second it waits and then plays once through, never at half speed.
    let loose = cue(3, "loose", Some("bow"));
    let shot = loop {
        match fixture.library.resolve(&loose) {
            Ok(shot) => break shot,
            Err(miss) => fixture.fetch(miss),
        };
    };
    let loose_ms = shot.release_ms.expect("a loose has a release");
    let act_ms = loose_ms + 1000.0;
    let length_ms = shot.length_ms;
    let fitted = fit_cue(&loose, shot, &moment(Some(Role::Actor), Some(act_ms)));
    assert_eq!(fitted.standing.rate, 1.0);
    assert!((fitted.duration_ms - length_ms).abs() < 1e-3);
    assert!((fitted.at_ms - 6000.0).abs() < 1e-3);
    // A script's delay is kept for a move that is no defence.
    let delayed = MotionCueView {
        delay_ms: 300,
        ..strike.clone()
    };
    assert_eq!(
        fit_cue(&delayed, resolved.clone(), &moment(None, None)).at_ms,
        5300.0
    );
    // A defence starts so its peak is on the blow, at its own pace when there is room.
    let parry = cue(2, "parry", Some("one_handed_blade"));
    let resolved = loop {
        match fixture.library.resolve(&parry) {
            Ok(resolved) => break resolved,
            Err(miss) => fixture.fetch(miss),
        };
    };
    let peak_ms = resolved.release_ms.expect("a parry has a peak");
    let defence = fit_cue(&parry, resolved.clone(), &moment(Some(Role::Target), None));
    assert!((defence.at_ms + peak_ms - 5000.0).abs() < 1e-3);
    assert_eq!(defence.standing.rate, 1.0);
    assert!((defence.fit.start_ms + peak_ms).abs() < 1e-3);
    assert_eq!(defence.fit.late_ms, 0.0);
    // With the blow nearly there it starts now, hurried by a quarter at most; its peak then
    // falls after the blow by what is left.
    let near = CueMoment {
        now_ms: 5000.0 - peak_ms * 0.75,
        ..moment(Some(Role::Target), None)
    };
    let hurried = fit_cue(&parry, resolved, &near);
    assert!((hurried.at_ms - near.now_ms).abs() < 1e-3);
    assert_eq!(hurried.standing.rate, 1.25);
    assert!((hurried.fit.late_ms - peak_ms * (0.8 - 0.75)).abs() < 1e-3);
}

#[test]
fn a_short_attack_waits_for_an_approaching_defence() {
    let mut parry = cue(2, "parry", Some("one_handed_blade"));
    parry.release_ms = Some(1100);
    let start = crate::motion_driver::after_defence_ms(1000., 360., 1120., &parry);
    assert!((start + 360. - 1120. - 1100. / 1.25 - FRAME_MS).abs() < 0.001);
    assert_eq!(
        crate::motion_driver::after_defence_ms(1000., 1500., 1120., &parry),
        1000.
    );
    parry.stop = true;
    assert_eq!(
        crate::motion_driver::after_defence_ms(1000., 360., 1120., &parry),
        1000.
    );
}

#[test]
fn a_figure_cued_while_it_walks_keeps_walking() {
    let mut fixture = Fixture::new();
    let mut animator = fixture.driven(Some(WeaponClass::OneHandedBlade));
    let pace = Pace {
        state: AnimState::Walk,
        step_ms: 1100.0,
        rate: 1.0,
    };
    let walking = input(Pose::Standing, Some(pace));
    let mut run = Run::default();
    run.play(&fixture, &mut animator, &walking, (0.0, 1500.0));
    let ground_m_s = SQUARE_M / 1.1;
    assert!(
        (animator.engine_speed_m_s() - ground_m_s).abs() < 0.1,
        "the gait is at {} m/s on a path walked at {ground_m_s} m/s",
        animator.engine_speed_m_s()
    );
    let moment = CueMoment {
        at_ms: 1600.0,
        now_ms: 1500.0,
        role: None,
        fallback: None,
        act_release_ms: None,
    };
    let fitted = fixture.fitted(
        &cue(1, "strike_right_to_left", Some("one_handed_blade")),
        &moment,
    );
    let until_ms = 1600.0 + fitted.duration_ms * 0.8;
    // The same figure walking on with no cue, to tell the strike from the walk.
    let mut walker = animator.clone();
    animator.cue(fitted);
    let (mut cued, mut walked) = (Run::default(), Run::default());
    cued.play(
        &fixture,
        &mut animator,
        &walking,
        (1500.0 + FRAME_MS, until_ms),
    );
    walked.play(
        &fixture,
        &mut walker,
        &walking,
        (1500.0 + FRAME_MS, until_ms),
    );
    assert_eq!(animator.cued_move(), Some("strike_right_to_left"));
    assert!(
        (animator.engine_speed_m_s() - ground_m_s).abs() < 0.1,
        "the figure slowed to {} m/s under the strike",
        animator.engine_speed_m_s()
    );
    // The legs keep the walker's stride under the strike, and the arm strikes over them.
    let apart = |bone| {
        cued.poses
            .iter()
            .zip(&walked.poses)
            .map(|((_, struck), (_, walked))| {
                struck
                    .rotation(bone)
                    .angle_to(walked.rotation(bone))
                    .to_degrees()
            })
            .fold(0.0, f32::max)
    };
    let stride = walked
        .poses
        .iter()
        .map(|(_, pose)| {
            let first = walked.poses[0].1.rotation(StandardBone::LeftUpperLeg);
            pose.rotation(StandardBone::LeftUpperLeg)
                .angle_to(first)
                .to_degrees()
        })
        .fold(0.0, f32::max);
    assert!(stride > 15.0, "the walker's legs swing {stride} degrees");
    for leg in [StandardBone::LeftUpperLeg, StandardBone::RightLowerLeg] {
        assert!(
            apart(leg) < 10.0,
            "{leg:?} leaves the stride by {} degrees",
            apart(leg)
        );
    }
    let arm = apart(StandardBone::RightUpperArm).max(apart(StandardBone::RightLowerArm));
    assert!(arm > 25.0, "the arm strikes {arm} degrees off the walk");
    let (turn, at_ms) = cued.largest_frame_turn_deg();
    assert!(
        turn <= 40.0,
        "a bone turns {turn} degrees in one frame at {at_ms} ms"
    );
}

#[test]
fn a_looping_move_holds_until_its_stop() {
    let mut fixture = Fixture::new();
    let mut animator = fixture.driven(None);
    let standing = input(Pose::Standing, None);
    let mut run = Run::default();
    run.play(&fixture, &mut animator, &standing, (0.0, 500.0));
    let moment = CueMoment {
        at_ms: 600.0,
        now_ms: 500.0,
        role: None,
        fallback: None,
        act_release_ms: None,
    };
    let looped = MotionCueView {
        looped: true,
        ..cue(1, "victory", None)
    };
    let fitted = fixture.fitted(&looped, &moment);
    let round_ms = fitted.duration_ms;
    animator.cue(fitted);
    let held_until_ms = 600.0 + round_ms * 2.5;
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (500.0 + FRAME_MS, held_until_ms),
    );
    assert_eq!(
        animator.cued_move(),
        Some("victory"),
        "it stopped by itself: {:?}",
        run.log
    );
    assert_eq!(run.logged(VfxPhase::Start)[0].why, "looped");
    animator.stop_cue(2, held_until_ms + 100.0);
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (held_until_ms + FRAME_MS, held_until_ms + 1500.0),
    );
    assert_eq!(animator.cued_move(), None);
    let ends = run.logged(VfxPhase::End);
    assert_eq!(ends.len(), 1, "{:?}", run.log);
    assert_eq!(ends[0].why, "stopped");
    assert!((ends[0].at_ms - (held_until_ms + 100.0)).abs() <= FRAME_MS);
    let (turn, at_ms) = run.largest_frame_turn_deg();
    assert!(
        turn <= 40.0,
        "a bone turns {turn} degrees in one frame at {at_ms} ms"
    );
}

#[test]
fn a_figure_without_a_machine_acts_as_it_did_before_cues() {
    let fixture = Fixture::new();
    let standing = input(Pose::Standing, None);
    let mut before = Animator::new(&fixture.manifest, 0.0);
    let mut cued = Animator::new(&fixture.manifest, 0.0);
    before.act_variant(AnimState::Melee, 400.0, 7);
    let log = MotionLog::clips(1, "strike_right_to_left", 0, 400.0, "no_machine");
    assert_eq!(log.driver, MotionDriverKind::Clips);
    cued.cue_clips(log.clone(), Some((AnimState::Melee, 7)));
    let (mut plain, mut with_cue) = (Run::default(), Run::default());
    plain.play(&fixture, &mut before, &standing, (0.0, 3000.0));
    with_cue.play(&fixture, &mut cued, &standing, (0.0, 3000.0));
    assert_eq!(with_cue.changes, plain.changes);
    assert_eq!(with_cue.states, plain.states);
    assert!(plain.states.contains(&AnimState::Melee));
    for ((_, one), (at_ms, other)) in plain.poses.iter().zip(&with_cue.poses) {
        assert_eq!(one, other, "the poses differ at {at_ms} ms");
    }
    assert_eq!(cued.engine_share(), 0.0);
    assert_eq!(with_cue.log, [log]);
    assert_eq!(
        motion_entry("hero", &with_cue.log[0]).part,
        "cue:1/take:0/driver:clips/why:no_machine"
    );
    assert!(plain.log.is_empty());
}

#[test]
fn a_fitted_cue_given_to_a_figure_with_no_machine_is_its_act_at_the_act_s_moment_and_logged() {
    let mut fixture = Fixture::new();
    let standing = input(Pose::Standing, None);
    let mut before = Animator::new(&fixture.manifest, 0.0);
    let mut cued = Animator::new(&fixture.manifest, 0.0);
    before.act_variant(AnimState::Melee, 400.0, 7);
    // The move waits for the act's release, but the figure has no machine to wait on.
    let moment = CueMoment {
        at_ms: 400.0,
        now_ms: 0.0,
        role: Some(Role::Actor),
        fallback: Some((AnimState::Melee, 7)),
        act_release_ms: Some(10_000.0),
    };
    let fitted = fixture.fitted(
        &cue(5, "strike_right_to_left", Some("one_handed_blade")),
        &moment,
    );
    assert!(fitted.at_ms > 400.0);
    cued.cue(fitted);
    let (mut plain, mut with_cue) = (Run::default(), Run::default());
    plain.play(&fixture, &mut before, &standing, (0.0, 3000.0));
    with_cue.play(&fixture, &mut cued, &standing, (0.0, 3000.0));
    assert_eq!(with_cue.changes, plain.changes);
    assert_eq!(
        with_cue.log,
        [MotionLog::clips(
            5,
            "strike_right_to_left",
            0,
            400.0,
            "no_machine"
        )]
    );
}

#[test]
fn an_act_no_cue_replaced_is_still_the_table_s_and_a_fall_ends_a_cued_move() {
    let mut fixture = Fixture::new();
    let mut animator = fixture.driven(Some(WeaponClass::OneHandedBlade));
    let standing = input(Pose::Standing, None);
    let mut run = Run::default();
    run.play(&fixture, &mut animator, &standing, (0.0, 600.0));
    // A cast with no cue: the table's clip shows, eased in, and the machine takes it back.
    animator.act_variant(AnimState::Cast, 700.0, 1);
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (600.0 + FRAME_MS, 1200.0),
    );
    assert_eq!(animator.state(), AnimState::Cast);
    assert_eq!(
        animator.engine_share(),
        0.0,
        "the table's cast is hidden by the machine"
    );
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (1200.0 + FRAME_MS, 4500.0),
    );
    assert_eq!(animator.state(), AnimState::Idle);
    assert!((animator.engine_share() - 1.0).abs() < 1e-6);
    assert!(run.log.is_empty(), "no cue, no motion line: {:?}", run.log);
    // A cued move gives way when the figure falls: the fall is the page's own.
    let moment = CueMoment {
        at_ms: 4600.0,
        now_ms: 4500.0,
        role: None,
        fallback: None,
        act_release_ms: None,
    };
    let fitted = fixture.fitted(&cue(3, "victory", None), &moment);
    animator.cue(fitted);
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (4500.0 + FRAME_MS, 4900.0),
    );
    assert_eq!(animator.cued_move(), Some("victory"));
    run.play(
        &fixture,
        &mut animator,
        &input(Pose::Down, None),
        (4900.0 + FRAME_MS, 5600.0),
    );
    assert_eq!(animator.cued_move(), None);
    assert_eq!(run.logged(VfxPhase::End)[0].why, "down");
    assert_eq!(animator.engine_share(), 0.0);
    // A cue due while the figure is down is not played, and is said so.
    let late = fixture.fitted(
        &cue(4, "victory", None),
        &CueMoment {
            at_ms: 5700.0,
            ..moment
        },
    );
    animator.cue(late);
    run.play(
        &fixture,
        &mut animator,
        &input(Pose::Down, None),
        (5600.0 + FRAME_MS, 6000.0),
    );
    let last = run.log.last().expect("a line");
    assert_eq!((last.cue, last.why.as_str()), (4, "not_standing"));
}

#[test]
fn preloaded_falls_and_both_recoveries_have_their_fitted_clips() {
    use df_anim::CombatMove::{DeathCollapse, GetUpFromBack, GetUpFromFront, Knockdown};
    let library = Fixture::fall_library();
    assert!(library.startup_files().is_empty());
    for movement in [Knockdown, DeathCollapse, GetUpFromBack, GetUpFromFront] {
        for variation in [0, 1, 12345] {
            let clip = library
                .fall_clip(movement, variation)
                .expect("a whole-body take");
            assert!(clip.duration_s() > 0.);
        }
    }
}

#[test]
fn a_heal_without_a_windup_is_ready_for_any_loadout() {
    let mut fixture = Fixture::new();
    let files = fixture.library.startup_files();
    assert!(files.windows(2).all(|pair| pair[0] < pair[1]));
    let takes = files
        .iter()
        .filter(|file| file.id.starts_with("heal"))
        .count();
    assert!(takes >= 3, "the shipped healing takes");
    assert!(fixture.fetch(MotionMiss::NotLoaded(files)));
    assert!(fixture.library.startup_files().is_empty());
    for class in [None, Some("staff"), Some("one_handed_hafted")] {
        for variation in 0..takes {
            let event = MotionCueView {
                variation: variation as u64,
                ..cue(1, "heal", class)
            };
            let resolved = fixture
                .library
                .resolve(&event)
                .expect("ready at the first cue");
            assert!(resolved.release_ms.is_some());
        }
    }
}

#[test]
fn preloaded_celebrations_are_ready_for_the_last_lua_event() {
    let mut fixture = Fixture::new();
    let files = fixture.library.startup_files();
    let cheers = files
        .iter()
        .filter(|file| file.id.starts_with("victory"))
        .count();
    assert!((1..12).contains(&cheers));
    assert!(fixture.fetch(MotionMiss::NotLoaded(files)));
    for (variation, class) in [(0, "two_handed_blade"), (1, "one_handed_blade")] {
        let event = MotionCueView {
            variation,
            ..cue(1, "victory", Some(class))
        };
        assert!(fixture.library.resolve(&event).is_ok());
    }
}

#[test]
fn the_library_names_the_files_it_needs_and_refuses_what_the_database_lacks() {
    let mut fixture = Fixture::new();
    // Nothing is in: a machine names its stance and gaits, a cue its clip.
    let Err(MotionMiss::NotLoaded(files)) = fixture.library.machine(0.9, None) else {
        panic!("a machine with no clip in");
    };
    assert!(!files.is_empty());
    let figure = fixture.library.missing_for_figure(Some(WeaponClass::Bow));
    assert!(
        figure.len() > files.len(),
        "a bow's own moves are fetched with its stance"
    );
    assert!(figure.len() < 30, "{} files for one figure", figure.len());
    let strike = cue(1, "strike_right_to_left", Some("one_handed_blade"));
    assert!(matches!(
        fixture.library.resolve(&strike),
        Err(MotionMiss::NotLoaded(_))
    ));
    while let Err(miss) = fixture.library.resolve(&strike) {
        fixture.fetch(miss);
    }
    assert!(fixture.library.missing_for_figure(None).len() >= files.len());
    // A key that names nothing, a stop and a stance are unplayable, not fetched.
    for unplayable in [
        cue(2, "moonwalk", None),
        cue(3, "jab", Some("lightsaber")),
        MotionCueView {
            motion: None,
            stop: true,
            ..cue(4, "jab", None)
        },
    ] {
        assert!(
            matches!(
                fixture.library.resolve(&unplayable),
                Err(MotionMiss::Unplayable(_))
            ),
            "{unplayable:?}"
        );
    }
    assert!(fixture.library.insert("no_such_record", b"{}").is_err());
}

#[test]
fn a_figure_handed_another_weapon_changes_stance_at_once_and_keeps_its_waiting_cue() {
    let mut fixture = Fixture::new();
    let mut animator = fixture.driven(Some(WeaponClass::OneHandedBlade));
    let standing = input(Pose::Standing, None);
    let mut run = Run::default();
    run.play(&fixture, &mut animator, &standing, (0.0, 1000.0));
    // The feed's line is read ahead of its act: the throw waits for its moment while the
    // javelin is already shown in the hand.
    let moment = CueMoment {
        at_ms: 2000.0,
        now_ms: 1000.0,
        role: Some(Role::Actor),
        fallback: Some((AnimState::Thrown, 0)),
        act_release_ms: None,
    };
    let throw = fixture.fitted(&cue(1, "overhand_throw", Some("thrown")), &moment);
    animator.cue(throw);
    assert!(animator.engine_busy() && !animator.engine_mid_move());
    let machine = fixture.machine(Some(WeaponClass::Thrown));
    animator.attach_engine(machine, Some(WeaponClass::Thrown), SQUARE_M);
    assert_eq!(
        animator.engine_weapon(),
        Some(Some(WeaponClass::Thrown)),
        "the stance is the shown weapon's from this frame"
    );
    assert_eq!(animator.engine_share(), 1.0, "the machine keeps the figure");
    let swap = run.poses.len();
    let same_frame = animator.pose(&fixture.clips, &fixture.bind, 1000.0);
    assert!(
        turn_deg(&run.poses[swap - 1].1, &same_frame) < 0.1,
        "the frame of the swap still shows the old stance"
    );
    run.play(
        &fixture,
        &mut animator,
        &standing,
        (1000.0 + FRAME_MS, 4500.0),
    );
    // It eases from the old stance into the new one, never through the manifest's clips.
    let (turn, at_ms) = run.largest_frame_turn_deg();
    assert!(
        turn <= 40.0,
        "a bone turns {turn} degrees in one frame at {at_ms} ms"
    );
    let eased = turn_deg(&run.poses[swap - 1].1, &run.poses[swap].1);
    assert!(
        eased <= 10.0,
        "the stance jumps {eased} degrees at the swap"
    );
    // The cue that waited on the old machine plays on the new one, at its moment.
    let starts = run.logged(VfxPhase::Start);
    assert_eq!(starts.len(), 1, "{:?}", run.log);
    assert_eq!(starts[0].key, "overhand_throw");
    assert_eq!(starts[0].driver, MotionDriverKind::Engine);
    assert!((starts[0].at_ms - 2000.0).abs() <= FRAME_MS);
}
