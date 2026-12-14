use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use df_rig::{
    Conventions, ELBOW_MAX_FLEXION_DEG, IkBackend, KNEE_MAX_FLEXION_DEG, Mat4, Quat, RigProfile,
    RiggedModel, StandardBone, StandardClip, StandardPose, Vec3,
};

/// Both IK backends behind `df_rig`'s port: every IK check holds for either.
const IK_BACKENDS: [IkBackend; 2] = [IkBackend::Keel, IkBackend::Native];

use crate::animator::{
    ATTACK_EVENT, Animator, CROSSFADE_MS, DAMAGE_EVENT, FLINCH_MS, FeedAct, FigureInput, Footing,
    GET_UP_MS, HURT_WAIT_MS, LIE_MS, Pace, Role, SPELL_EVENT, STRIKE_MS, action_ms, action_ms_for,
    aim_turn, body_anchors, change_entry, feed_acts, figure_matrix, footing, ground_lift,
    idle_phase_ms, load_entry, move_pace_for, moving_state, pace, plant_standing_feet,
    release_hand, release_ms, release_ms_for, release_pose, release_pose_for,
};
use crate::figures::Pose;
use crate::models::{
    AnimProfile, AnimState, AnimStyle, ModelManifest, Motion, Procedural, Resolved, SrdClass,
    SrdSpecies, StateEntry,
};
use crate::sprites::FEET_LIFT_M;
use crate::wire::{CoverView, CueKind, CueView, FeedLine, ShotView};

fn models_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

#[test]
fn a_stagger_cannot_leave_its_square_after_the_hurt_act_ends() {
    let clip = StandardClip::from_json(
        &std::fs::read(models_folder().join("motions/stagger_right-v2.clip.json")).unwrap(),
    )
    .unwrap();
    let mut furthest = 0.0_f32;
    for frame in 0..=(clip.duration_s() * 60.) as usize {
        let mut pose = clip.sample(frame as f32 / 60., false);
        let before = pose.hips_travel();
        furthest = furthest.max(before.x.hypot(before.z));
        crate::animator::on_square(&mut pose);
        let after = pose.hips_travel();
        assert!(after.x.hypot(after.z) <= 0.26);
        assert_eq!(before.y, after.y);
    }
    assert!(furthest > 0.26, "the test clip needs real root travel");
}

#[test]
fn ducking_from_a_bent_guard_keeps_the_knees_inside_their_range() {
    for start in [0., 0.45, 0.85, 1.25] {
        let mut pose = StandardPose::REST;
        let knee = StandardBone::LeftLowerLeg;
        pose.set_rotation(knee, Quat::from_axis_angle(Vec3::new(1., 0., 0.), start));
        crate::animator::duck(&mut pose, 1.);
        let angle = pose.rotation(knee).angle_to(Quat::IDENTITY);
        assert!((angle - 2.04).abs() < 0.001);
        assert!(pose.hips_travel().y > -0.5);
    }
}

#[test]
fn the_strike_crosses_contact_once_without_a_hold() {
    use crate::animator::contact_share;
    assert_eq!(contact_share(0.), 1.);
    for sign in [-1., 1.] {
        assert_eq!(contact_share(sign * 0.34), 0.);
        for ms in 1..280 {
            let t = ms as f32 * 0.001;
            assert!(contact_share(t * sign) < contact_share((t - 0.001) * sign));
        }
    }
}

#[test]
fn contact_reads_before_a_damage_roll_and_the_defender_does_not_counterattack() {
    let mut unrevealed = StandardPose::REST;
    let guard = StandardPose::REST;
    crate::animator::brace_for_hit(&mut unrevealed, Some(&guard), 100., false);
    assert!(
        unrevealed
            .rotation(StandardBone::Chest)
            .angle_to(Quat::IDENTITY)
            > 0.2
    );
    let arm = StandardBone::RightUpperArm;
    let mut recoil = StandardPose::REST;
    crate::animator::brace_for_hit(&mut recoil, Some(&guard), 310., false);
    assert!(recoil.rotation(arm).angle_to(Quat::IDENTITY) > 0.18);
    assert_eq!(recoil.hips_travel(), guard.hips_travel());
    let mut stagger = StandardPose::REST;
    stagger.set_rotation(arm, Quat::from_axis_angle(Vec3::UP, 1.));
    crate::animator::brace_for_hit(&mut stagger, Some(&guard), 250., true);
    assert!(stagger.rotation(arm).angle_to(Quat::IDENTITY) < 0.14);
    for ms in [0., 65., 730., 1300.] {
        let mut lifted = StandardPose::REST;
        let knee = StandardBone::LeftUpperLeg;
        lifted.set_rotation(knee, Quat::from_axis_angle(Vec3::UP, 1.));
        crate::animator::brace_for_hit(&mut lifted, Some(&guard), ms, true);
        assert!(lifted.rotation(knee).angle_to(Quat::IDENTITY) < 0.14);
    }
    let mut settled = StandardPose::REST;
    crate::animator::brace_for_hit(&mut settled, Some(&guard), 1300., false);
    assert_eq!(settled, guard);
}

#[test]
fn an_authored_stagger_enters_from_the_guard_before_throwing_the_head_back() {
    let guard = StandardPose::REST;
    for ms in [0., 30., 76., 180.] {
        let mut pose = guard.clone();
        for joint in [StandardBone::Head, StandardBone::Chest] {
            pose.set_rotation(joint, Quat::from_axis_angle(Vec3::UP, 0.6));
        }
        crate::animator::brace_for_hit(&mut pose, Some(&guard), ms, true);
        for joint in [StandardBone::Head, StandardBone::Chest] {
            let turn = pose.rotation(joint).angle_to(guard.rotation(joint));
            let range = if ms < 31. {
                0.0..0.06
            } else if ms < 100. {
                0.25..0.36
            } else {
                0.59..0.61
            };
            assert!(range.contains(&turn), "reaction at {ms} ms: {turn}");
        }
    }
}

#[test]
fn settling_after_a_hit_changes_the_head_through_the_roll_and_releases_completely() {
    let mut poses = [StandardPose::REST, StandardPose::REST, StandardPose::REST];
    for (pose, age) in poses.iter_mut().zip([1020., 1970., 3100.]) {
        crate::animator::settle_hit(pose, age);
        assert_eq!(pose.hips_travel(), StandardPose::REST.hips_travel());
        assert_eq!(pose.rotation(StandardBone::LeftUpperLeg), Quat::IDENTITY);
    }
    assert!(
        poses[0]
            .rotation(StandardBone::Head)
            .angle_to(poses[1].rotation(StandardBone::Head))
            > 0.13
    );
    assert_eq!(poses[2], StandardPose::REST);
}

/// The manifest the page loads.
fn manifest() -> ModelManifest {
    let bytes = std::fs::read(models_folder().join("manifest.json")).expect("the manifest");
    let manifest: ModelManifest = serde_json::from_slice(&bytes).expect("the manifest parses");
    manifest.validate().expect("the manifest is whole");
    manifest
}

/// The manifest with the procedural motions the bought clips replaced back in their states, as
/// a manifest without those clips plays them.
fn procedural_manifest() -> ModelManifest {
    let mut manifest = manifest();
    for (state, entry) in [
        (AnimState::Idle, StateEntry::Procedural(Procedural::Breathe)),
        (AnimState::Melee, StateEntry::Procedural(Procedural::Strike)),
        (
            AnimState::MeleeHeavy,
            StateEntry::Fallback(AnimState::Melee),
        ),
        (AnimState::Hurt, StateEntry::Procedural(Procedural::Flinch)),
        (AnimState::Down, StateEntry::Fallback(AnimState::Prone)),
        (AnimState::Death, StateEntry::Fallback(AnimState::Prone)),
    ] {
        manifest.states.insert(state, entry);
    }
    manifest
        .validate()
        .expect("the procedural manifest is whole");
    manifest
}

/// The standard clips the manifest lists.
fn clips(manifest: &ModelManifest) -> BTreeMap<String, StandardClip> {
    manifest
        .clips
        .iter()
        .map(|(id, entry)| {
            let bytes = std::fs::read(models_folder().join(&entry.file)).expect("a clip file");
            (
                id.clone(),
                StandardClip::from_json(&bytes).expect("a clip reads"),
            )
        })
        .collect()
}

fn cue(kind: CueKind) -> CueView {
    CueView {
        kind,
        spell: None,
        attack: None,
        damage_type: None,
        condition: None,
        from: None,
        to: None,
        thrown: false,
        heavy: false,
        feature: None,
    }
}

/// A line of `kind` by `actor` at `target`, which it hits or misses (`None` for no roll), with
/// `cue`.
fn line(
    kind: &str,
    actor: &str,
    target: &str,
    hit: Option<bool>,
    cue: Option<CueView>,
) -> FeedLine {
    FeedLine {
        seq: 1,
        kind: kind.to_owned(),
        text: String::new(),
        actor: Some(actor.to_owned()),
        target: Some(target.to_owned()),
        path: Vec::new(),
        shots: hit
            .map(|hit| ShotView {
                target: target.to_owned(),
                cover: CoverView::None,
                hit: Some(hit),
                critical: false,
            })
            .into_iter()
            .collect(),
        area: None,
        cue,
        motions: Vec::new(),
    }
}

fn act(id: &str, state: AnimState, role: Role) -> FeedAct {
    FeedAct {
        id: id.to_owned(),
        state,
        role,
    }
}

fn standing(moving: Option<Pace>) -> FigureInput {
    FigureInput {
        pose: Pose::Standing,
        moving,
        flash: 0.0,
        heading: 0.0,
    }
}

#[test]
fn a_crossing_belongs_to_the_defending_role_of_a_missed_roll_only() {
    use crate::animator::Crossing;
    use crate::motion_driver_tests::cue as motion;
    let mut roll = line(
        ATTACK_EVENT,
        "hero",
        "guard",
        Some(false),
        Some(cue(CueKind::Melee)),
    );
    let mut reply = motion(2, "parry", Some("polearm"));
    reply.actor = "guard".into();
    roll.motions = vec![motion(1, "slash", Some("polearm")), reply];
    assert!(Crossing::applies(&roll));
    roll.shots[0].hit = Some(true);
    assert!(!Crossing::applies(&roll));
    roll.shots[0].hit = Some(false);
    roll.motions[1].motion = Some("dodge".into());
    assert!(!Crossing::applies(&roll));
    roll.motions[1].motion = Some("parry".into());
    roll.motions[1].actor = "ally".into();
    assert!(!Crossing::applies(&roll));
}

#[test]
fn an_attack_is_acted_out_by_its_weapon_and_a_miss_by_its_target() {
    let melee = line(
        ATTACK_EVENT,
        "hero-3",
        "goblin-1",
        Some(true),
        Some(cue(CueKind::Melee)),
    );
    assert_eq!(
        feed_acts(&melee),
        vec![act("hero-3", AnimState::Melee, Role::Actor)]
    );
    let heavy = line(
        ATTACK_EVENT,
        "hero-9",
        "goblin-1",
        Some(false),
        Some(CueView {
            heavy: true,
            ..cue(CueKind::Melee)
        }),
    );
    assert_eq!(
        feed_acts(&heavy),
        vec![
            act("hero-9", AnimState::MeleeHeavy, Role::Actor),
            act("goblin-1", AnimState::Parry, Role::Target),
        ]
    );
    // The swing starts before the die lands, so a critical hit swings as any blow does.
    let mut critical = melee.clone();
    critical.shots[0].critical = true;
    assert_eq!(feed_acts(&critical)[0].state, feed_acts(&melee)[0].state);
    let mut heavy_critical = heavy.clone();
    heavy_critical.shots[0].critical = true;
    assert_eq!(feed_acts(&heavy_critical)[0].state, AnimState::MeleeHeavy);
    let thrown = line(
        ATTACK_EVENT,
        "hero-7",
        "goblin-1",
        Some(false),
        Some(CueView {
            thrown: true,
            ..cue(CueKind::Ranged)
        }),
    );
    assert_eq!(
        feed_acts(&thrown),
        vec![
            act("hero-7", AnimState::Thrown, Role::Actor),
            act("goblin-1", AnimState::Dodge, Role::Target),
        ]
    );
    let bow = line(
        ATTACK_EVENT,
        "hero-3",
        "goblin-1",
        Some(true),
        Some(cue(CueKind::Ranged)),
    );
    assert_eq!(
        feed_acts(&bow),
        vec![act("hero-3", AnimState::Ranged, Role::Actor)]
    );
}

#[test]
fn a_spell_is_acted_out_by_its_cast_and_damage_by_its_target() {
    let spell_attack = line(
        ATTACK_EVENT,
        "hero-6",
        "goblin-1",
        Some(true),
        Some(CueView {
            spell: Some("fire_bolt".to_owned()),
            ..cue(CueKind::Ranged)
        }),
    );
    assert!(feed_acts(&spell_attack).is_empty(), "the cast acts it out");
    let cast = line(SPELL_EVENT, "hero-6", "goblin-1", None, None);
    assert_eq!(
        feed_acts(&cast),
        vec![act("hero-6", AnimState::Cast, Role::Actor)]
    );
    let damage = line(DAMAGE_EVENT, "hero-6", "goblin-1", None, None);
    assert_eq!(
        feed_acts(&damage),
        vec![act("goblin-1", AnimState::Hurt, Role::Target)]
    );
    let moved = line("move", "hero-6", "goblin-1", None, None);
    assert!(feed_acts(&moved).is_empty());
}

#[test]
fn a_walk_is_paced_so_its_feet_keep_to_the_ground() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let locomotion = manifest.locomotion;
    assert_eq!(moving_state(2, &locomotion), AnimState::Walk);
    assert_eq!(moving_state(3, &locomotion), AnimState::Run);
    for (state, clip) in [(AnimState::Walk, "walk"), (AnimState::Run, "run")] {
        let planted = clips[clip]
            .planted_speed_hip_heights_per_s()
            .expect("a locomotion clip knows its ground speed");
        let [shortest_ms, longest_ms] = locomotion.square_ms;
        for hip_height_m in [0.6, 0.9, 1.0] {
            let paced = pace(state, planted, hip_height_m, 1.5, &locomotion);
            assert!((shortest_ms..=longest_ms).contains(&paced.step_ms));
            // The clip's ground speed at its rate is the figure's speed over the squares.
            let clip_mps = paced.rate * planted * hip_height_m;
            let figure_mps = 1.5 / (paced.step_ms as f32 / 1000.0);
            assert!(
                (clip_mps - figure_mps).abs() < 1e-3,
                "{clip} at hips {hip_height_m}: {clip_mps} against {figure_mps}"
            );
        }
    }
}

#[test]
fn idle_fades_into_a_walk_and_back() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let bind = StandardPose::REST;
    let mut animator = Animator::new(&manifest, 0.0);
    assert!(
        animator
            .update(&manifest, &clips, &standing(None), 0.0)
            .is_empty()
    );
    let walking = Pace {
        state: AnimState::Walk,
        step_ms: 700.0,
        rate: 1.2,
    };
    let changes = animator.update(&manifest, &clips, &standing(Some(walking)), 100.0);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].from, AnimState::Idle);
    assert_eq!(changes[0].to, AnimState::Walk);
    assert_eq!(changes[0].resolved.motion, Motion::Clip("walk".to_owned()));
    let idle = animator.pose(&clips, &bind, 100.0);
    let walked = animator.pose(&clips, &bind, 100.0 + CROSSFADE_MS);
    let halfway = animator.pose(&clips, &bind, 100.0 + CROSSFADE_MS * 0.5);
    let thigh = StandardBone::LeftUpperLeg;
    let swing = idle.rotation(thigh).angle_to(walked.rotation(thigh));
    let part = idle.rotation(thigh).angle_to(halfway.rotation(thigh));
    assert!(
        part > 0.0 && part < swing,
        "halfway through the fade the thigh is between ({part} of {swing})"
    );
    let changes = animator.update(&manifest, &clips, &standing(None), 2000.0);
    assert_eq!(changes[0].to, AnimState::Idle);
    assert_eq!(animator.state(), AnimState::Idle);
}

#[test]
fn a_cast_plays_its_clip_once_at_its_speed_then_the_figure_stands_again() {
    let manifest = manifest();
    let clips = clips(&manifest);
    // The cast plays faster than imported, about 1.7 s, and its spell leaves the hands as they
    // thrust forward (1.7 s into the clip as imported).
    let length_ms = action_ms(&manifest, &clips, AnimState::Cast).expect("a cast has a length");
    let speed = f64::from(manifest.clips["cast"].speed);
    assert!((length_ms - f64::from(clips["cast"].duration_s()) * 1000.0 / speed).abs() < 1e-3);
    assert!(
        (1500.0..=1800.0).contains(&length_ms),
        "cast {length_ms} ms"
    );
    let release = release_ms(&manifest, AnimState::Cast);
    assert!(
        (release - 1700.0 / speed).abs() < 1e-3,
        "release {release} ms"
    );
    assert!(release < length_ms);
    // A bought clip, trimmed on import to its swing, plays once at its speed, and its blow
    // lands at its contact frame: the attack's 2.03 s swing at 1.3, landing 0.713 s in.
    let melee_ms = action_ms(&manifest, &clips, AnimState::Melee).expect("a swing");
    let swing_s = f64::from(clips["attack"].duration_s());
    assert!(
        (swing_s - 2.033).abs() < 0.01,
        "the attack's swing lasts {swing_s} s"
    );
    assert!(
        (melee_ms - swing_s / 1.3 * 1000.0).abs() < 0.5,
        "{melee_ms}"
    );
    let blow = release_ms(&manifest, AnimState::Melee);
    assert!((blow - 0.713 / 1.3 * 1000.0).abs() < 0.5, "{blow}");
    for (state, (shortest, longest)) in [
        (AnimState::Melee, (1200.0, 1600.0)),
        (AnimState::MeleeHeavy, (1200.0, 1600.0)),
        (AnimState::Ranged, (1500.0, 2000.0)),
        (AnimState::Hurt, (700.0, 900.0)),
    ] {
        let played = action_ms(&manifest, &clips, state).expect("a clip");
        assert!(
            (shortest..=longest).contains(&played),
            "{state:?} plays {played} ms"
        );
        assert!(release_ms(&manifest, state) < played);
    }
    assert_eq!(release_ms(&manifest, AnimState::Hurt), 0.0);
    // Without its clip a strike's blow lands 60% of the way through it.
    let procedural = procedural_manifest();
    assert!((release_ms(&procedural, AnimState::Melee) - STRIKE_MS * 0.6).abs() < 1e-3);
    assert_eq!(
        action_ms(&procedural, &clips, AnimState::Melee),
        Some(STRIKE_MS)
    );
    let mut animator = Animator::new(&manifest, 0.0);
    animator.act(AnimState::Cast, 500.0);
    assert!(
        animator
            .update(&manifest, &clips, &standing(None), 400.0)
            .is_empty()
    );
    let changes = animator.update(&manifest, &clips, &standing(None), 520.0);
    assert_eq!(changes[0].to, AnimState::Cast);
    assert_eq!(changes[0].at_ms, 500.0);
    assert!((changes[0].duration_ms - length_ms).abs() < 1e-6);
    let entry = change_entry("hero-6", &changes[0]);
    assert_eq!(entry.recipe, "anim:hero-6:cast");
    assert_eq!(entry.part, "from:idle/clip:cast");
    animator.update(&manifest, &clips, &standing(None), 500.0 + length_ms - 10.0);
    assert_eq!(animator.state(), AnimState::Cast);
    let changes = animator.update(&manifest, &clips, &standing(None), 500.0 + length_ms + 10.0);
    assert_eq!(changes[0].from, AnimState::Cast);
    assert_eq!(changes[0].to, AnimState::Idle);
}

#[test]
fn a_state_without_a_clip_plays_its_fallback_and_says_so() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let mut animator = Animator::new(&manifest, 0.0);
    animator.act(AnimState::Critical, 0.0);
    let changes = animator.update(&manifest, &clips, &standing(None), 10.0);
    assert_eq!(
        changes[0].resolved.motion,
        Motion::Clip("axe_chop".to_owned())
    );
    let entry = change_entry("hero-9", &changes[0]);
    assert_eq!(entry.recipe, "anim:hero-9:critical");
    assert_eq!(entry.part, "from:idle/clip:axe_chop/fallback:critical");
    let procedural = procedural_manifest();
    let mut animator = Animator::new(&procedural, 0.0);
    animator.act(AnimState::Critical, 0.0);
    let changes = animator.update(&procedural, &clips, &standing(None), 10.0);
    let entry = change_entry("hero-9", &changes[0]);
    assert_eq!(
        entry.part,
        "from:idle/clip:procedural:strike/fallback:critical.melee_heavy"
    );
}

#[test]
fn a_hurt_flinches_when_the_hit_flash_shows_or_at_its_deadline() {
    let manifest = procedural_manifest();
    let clips = clips(&manifest);
    let bind = StandardPose::REST;
    let mut animator = Animator::new(&manifest, 0.0);
    animator.act(AnimState::Hurt, 100.0);
    assert!(
        animator
            .update(&manifest, &clips, &standing(None), 300.0)
            .is_empty()
    );
    let flashed = FigureInput {
        flash: 0.9,
        ..standing(None)
    };
    let changes = animator.update(&manifest, &clips, &flashed, 400.0);
    assert_eq!(changes[0].to, AnimState::Hurt);
    assert_eq!(changes[0].from, AnimState::Idle);
    assert_eq!(
        animator.state(),
        AnimState::Idle,
        "the flinch is laid over the base"
    );
    let still = animator.pose(&clips, &bind, 400.0);
    let recoiled = animator.pose(&clips, &bind, 400.0 + FLINCH_MS * 0.5);
    let head = StandardBone::Head;
    assert!(still.rotation(head).angle_to(recoiled.rotation(head)) > 0.1);
    let mut late = Animator::new(&manifest, 0.0);
    late.act(AnimState::Hurt, 100.0);
    assert!(
        late.update(
            &manifest,
            &clips,
            &standing(None),
            100.0 + HURT_WAIT_MS - 1.0
        )
        .is_empty()
    );
    let changes = late.update(&manifest, &clips, &standing(None), 100.0 + HURT_WAIT_MS);
    assert_eq!(changes[0].to, AnimState::Hurt);
}

#[test]
fn a_dead_figure_lies_down_on_its_base_and_stays_above_the_floor() {
    let manifest = procedural_manifest();
    let clips = clips(&manifest);
    let mut animator = Animator::new(&manifest, 0.0);
    animator.act(AnimState::Melee, 0.0);
    animator.update(&manifest, &clips, &standing(None), 10.0);
    let dead = FigureInput {
        pose: Pose::Dead,
        ..standing(None)
    };
    let changes = animator.update(&manifest, &clips, &dead, 20.0);
    assert_eq!(
        changes[0].to,
        AnimState::Death,
        "death cuts the strike short"
    );
    assert_eq!(
        changes[0].resolved.motion,
        Motion::Procedural(Procedural::Lie)
    );
    assert_eq!(changes[0].resolved.fallbacks, vec![AnimState::Death]);
    animator.update(&manifest, &clips, &dead, 20.0 + LIE_MS * 0.5);
    // Half the time since it began lying (10 ms of it counted on the frame it fell).
    assert!((animator.lie_share() - 0.5).abs() < 0.03);
    animator.update(&manifest, &clips, &dead, 20.0 + LIE_MS * 2.0);
    assert_eq!(animator.lie_share(), 1.0);
    animator.act(AnimState::Cast, 2000.0);
    assert!(
        animator.update(&manifest, &clips, &dead, 2100.0).is_empty(),
        "the dead do not cast"
    );
}

#[test]
fn a_bought_hurt_plays_its_clip_and_a_fall_holds_on_the_floor_until_it_stands_slowly() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let bind = StandardPose::REST;
    let mut animator = Animator::new(&manifest, 0.0);
    animator.act(AnimState::Hurt, 0.0);
    let flashed = FigureInput {
        flash: 0.9,
        ..standing(None)
    };
    let changes = animator.update(&manifest, &clips, &flashed, 10.0);
    assert_eq!(
        changes[0].resolved.motion,
        Motion::Clip("hit_reaction".to_owned())
    );
    assert_eq!(
        animator.state(),
        AnimState::Hurt,
        "the hurt clip plays as an action"
    );
    let down = FigureInput {
        pose: Pose::Down,
        ..standing(None)
    };
    let changes = animator.update(&manifest, &clips, &down, 1000.0);
    assert_eq!(changes[0].to, AnimState::Down);
    assert_eq!(
        changes[0].resolved.motion,
        Motion::Clip("dying_backwards".to_owned())
    );
    let fall_ms = 1000.0 + (2.2 - 0.35) * 1000.0;
    let fallen = animator.pose(&clips, &bind, fall_ms + 100.0);
    let later = animator.pose(&clips, &bind, fall_ms + 5000.0);
    let hips = StandardBone::Hips;
    assert!(
        fallen.rotation(hips).angle_to(later.rotation(hips)) < 1e-4,
        "the fall holds its last frame"
    );
    let dead = FigureInput {
        pose: Pose::Dead,
        ..standing(None)
    };
    assert!(
        animator
            .update(&manifest, &clips, &dead, fall_ms + 6000.0)
            .is_empty(),
        "down becoming dead does not fall again"
    );
    assert_eq!(animator.state(), AnimState::Death);
    let still = animator.pose(&clips, &bind, fall_ms + 6000.0);
    assert!(still.rotation(hips).angle_to(later.rotation(hips)) < 1e-4);
    // Healed but still lying, prone keeps the fall's pose rather than swapping to the
    // procedural lie.
    let prone = FigureInput {
        pose: Pose::Prone,
        ..standing(None)
    };
    assert!(
        animator
            .update(&manifest, &clips, &prone, fall_ms + 6500.0)
            .is_empty(),
        "prone after a fall does not pop to another lying pose"
    );
    assert!(animator.lie_share() == 0.0);
    let healed = animator.pose(&clips, &bind, fall_ms + 6500.0);
    assert!(healed.rotation(hips).angle_to(later.rotation(hips)) < 1e-4);
    // Raised, it gets up over a blend of its own, not in a crossfade's blink.
    let raised_ms = fall_ms + 7000.0;
    animator.update(&manifest, &clips, &standing(None), raised_ms);
    let rise = |ms: f64| animator.pose(&clips, &bind, raised_ms + ms).hips_travel().y;
    let (lying_y, standing_y) = (rise(0.0), rise(GET_UP_MS));
    let share = (rise(CROSSFADE_MS) - lying_y) / (standing_y - lying_y);
    assert!(
        share > 0.1 && share < 0.4,
        "a crossfade in it is {share} of the way up"
    );
}

/// A model 1.8 units tall with its feet at y 0.1 and its back 0.3 behind its hips at z 0.2.
fn test_footing() -> Footing {
    Footing {
        support: Vec::new(),
        feet: [0.05, 0.1, 0.2],
        height: 1.8,
        back: 0.3,
        sole: 0.15,
        crown: 0.35,
    }
}

/// The corners of `footing`'s model.
fn corners(footing: &Footing) -> Vec<Vec3> {
    let [x, y, z] = footing.feet;
    let mut corners = Vec::new();
    for dx in [-0.4, 0.4] {
        for dy in [0.0, footing.height] {
            for dz in [-footing.back, 0.25] {
                corners.push(Vec3::new(x + dx, y + dy, z + dz));
            }
        }
    }
    corners
}

#[test]
fn a_figure_stands_on_its_base_at_its_height_and_faces_its_heading() {
    let footing = test_footing();
    let base = [3.0, 1.0, -2.0];
    let scale = 1.7 / footing.height;
    let matrix = figure_matrix(base, std::f32::consts::FRAC_PI_2, scale, &footing, 0.0);
    let feet = matrix.transform_point(Vec3::from_array(footing.feet));
    assert!((feet - Vec3::new(3.0, 1.0 + FEET_LIFT_M, -2.0)).length() < 1e-5);
    let [x, y, z] = footing.feet;
    let head = matrix.transform_point(Vec3::new(x, y + footing.height, z));
    assert!((head.y - feet.y - 1.7).abs() < 1e-5);
    // Facing +X: what is in front of the model (+Z) is toward +X.
    let front = matrix.transform_point(Vec3::new(x, y, z + 1.0));
    assert!((front - feet - Vec3::new(scale, 0.0, 0.0)).length() < 1e-5);
}

#[test]
fn a_lying_figure_lies_along_its_base_above_the_floor() {
    let footing = test_footing();
    let base = [0.0, 2.0, 0.0];
    let scale = 1.2 / footing.height;
    for share in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let matrix = figure_matrix(base, 0.0, scale, &footing, share);
        let lowest = corners(&footing)
            .into_iter()
            .map(|corner| matrix.transform_point(corner).y)
            .fold(f32::MAX, f32::min);
        assert!(
            lowest >= base[1] + FEET_LIFT_M - 1e-4,
            "{share}: a corner sinks to {lowest}"
        );
        assert!(
            lowest < base[1] + FEET_LIFT_M + 0.03,
            "{share}: it floats at {lowest}, off its base"
        );
    }
    let lying = figure_matrix(base, 0.0, scale, &footing, 1.0);
    let [x, y, z] = footing.feet;
    let feet = lying.transform_point(Vec3::new(x, y, z));
    let head = lying.transform_point(Vec3::new(x, y + footing.height, z));
    assert!((feet.y - head.y).abs() < 1e-4, "it lies flat");
    assert!((feet.z + head.z).abs() < 1e-4, "centred on its base");
    assert!(head.z < feet.z, "its head away from where it faced");
}

#[test]
fn a_figure_turns_smoothly_the_short_way_round() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let mut animator = Animator::new(&manifest, 0.0);
    let facing = |heading| FigureInput {
        heading,
        ..standing(None)
    };
    animator.update(&manifest, &clips, &facing(3.0), 0.0);
    assert_eq!(animator.heading(), Some(3.0));
    animator.update(&manifest, &clips, &facing(-3.0), 10.0);
    let turned = animator.heading().expect("a heading");
    assert!(
        turned > 3.0 && turned < 3.2,
        "the short way, a little: {turned}"
    );
    animator.update(&manifest, &clips, &facing(-3.0), 1000.0);
    let turned = animator.heading().expect("a heading");
    assert!((turned - (-3.0 + std::f32::consts::TAU)).abs() < 1e-4);
}

#[test]
fn a_model_load_is_logged_with_its_bones_and_time() {
    let entry = load_entry("maren", 22, 1500.0, 312.0);
    assert_eq!(entry.recipe, "anim:loaded:maren");
    assert_eq!(entry.part, "bones-22-of-22");
    assert_eq!(entry.duration_ms, 312.0);
}

/// `model`'s vertices skinned by `joints` and placed by `placed`, as the page's shader does.
fn skinned(model: &RiggedModel, joints: &[[f32; 16]], placed: &Mat4) -> Vec<Vec3> {
    let mesh = &model.mesh;
    mesh.positions
        .iter()
        .zip(&mesh.joints)
        .zip(&mesh.weights)
        .map(|((position, joint), weight)| {
            let point = Vec3::from_array(*position);
            let mut sum = Vec3::ZERO;
            for (index, share) in joint.iter().zip(weight) {
                sum = sum + Mat4(joints[usize::from(*index)]).transform_point(point) * *share;
            }
            placed.transform_point(sum)
        })
        .collect()
}

#[test]
fn the_starter_mantles_do_not_lift_with_either_wrist() {
    let manifest = manifest();
    for (name, scale) in [("lyra", 1.), ("vex", 1.7 / 1.2)] {
        let entry = &manifest.characters[name];
        let glb = std::fs::read(models_folder().join(&entry.model)).unwrap();
        let mut model = RiggedModel::from_glb(&glb).unwrap();
        let table = Conventions::from_json(
            &std::fs::read(models_folder().join(&manifest.skeletons)).unwrap(),
        )
        .unwrap();
        let profile = RigProfile::new(&model.rig, table.get(&entry.convention).unwrap()).unwrap();
        assert_eq!(
            crate::battle_cast::release_mantle(&mut model, "custom/other.glb"),
            0
        );
        let corrected = crate::battle_cast::release_mantle(&mut model, &entry.model);
        assert!(corrected > 500, "{name} {corrected}");
        model.repair_skin(&profile);
        let mut hands = 0;
        for (i, &[x, y, z]) in model.mesh.positions.iter().enumerate() {
            let [x, y, z] = [x, y, z].map(|a| a * scale);
            if x.abs() < 0.2 || !(0.7..=0.9).contains(&y) {
                continue;
            }
            let wrist = model.mesh.joints[i]
                .iter()
                .zip(model.mesh.weights[i])
                .any(|(&j, w)| matches!(j,10..=12 | 15..=17) && w > 0.01);
            if z < -0.01 {
                assert!(!wrist, "{name} {i}");
            }
            if z > 0.05 && wrist {
                hands += 1
            }
        }
        assert!(hands > 300, "{name} {hands}");
    }
}

#[test]
fn the_dodge_roll_is_on_its_shoulders_at_contact_and_recovers_on_its_square() {
    use crate::animator::dodge_start_ms;
    let manifest = manifest();
    let clips = clips(&manifest);
    let conventions =
        Conventions::from_json(&std::fs::read(models_folder().join(&manifest.skeletons)).unwrap())
            .unwrap();
    let rogue = AnimProfile {
        anim_style: Some("rogue_prowl".to_owned()),
        ..AnimProfile::default()
    };
    let contact = 2000.;
    let start = dodge_start_ms(&manifest, &rogue, 95, 1000., contact);
    assert!((contact - start - 644.44).abs() < 1.);
    assert_eq!(dodge_start_ms(&manifest, &rogue, 95, 1930., contact), 1930.);
    let mut checked = 0;
    for name in ["assassin", "vex", "lyra", "goblin", "kaelen"] {
        let entry = &manifest.characters[name];
        let Ok(glb) = std::fs::read(models_folder().join(&entry.model)) else {
            continue;
        };
        let model = RiggedModel::from_glb(&glb).unwrap();
        let profile =
            RigProfile::new(&model.rig, conventions.get(&entry.convention).unwrap()).unwrap();
        let footing = footing(&model, &profile);
        let height = entry.height_m().unwrap();
        let scale = height / footing.height;
        let mut anim = Animator::with_profile(&manifest, rogue.clone(), 0.);
        anim.update(&manifest, &clips, &standing(None), 1000.);
        anim.act_variant(AnimState::Dodge, start, 95);
        let (mut locals, mut worlds, mut joints) = (Vec::new(), Vec::new(), Vec::new());
        let mut last: Option<f32> = None;
        let mut inverted = false;
        for i in 0..=49 {
            let ms = start + f64::from(i) * 1000. / 45.;
            anim.update(&manifest, &clips, &standing(None), ms);
            let rolling = anim.rolling();
            assert_eq!(rolling, anim.off_feet());
            let pose = anim.pose(&clips, profile.bind_pose(), ms);
            if (27..=32).contains(&i) {
                for knee in [StandardBone::LeftLowerLeg, StandardBone::RightLowerLeg] {
                    let flex = pose.rotation(knee).angle_to(Quat::IDENTITY).to_degrees();
                    assert!(
                        (95.0..=KNEE_MAX_FLEXION_DEG + 0.1).contains(&flex),
                        "{name} knee {knee:?} {i}: {flex}"
                    );
                }
            }
            profile.pose_locals(&model.rig, &pose, &mut locals);
            model.rig.world_matrices(&locals, &mut worlds);
            model.skin.joint_matrices(&worlds, &mut joints);
            let along = anim.roll_offset(ms, height, 1.524);
            let lift = ground_lift(&profile, &worlds, &footing, rolling) * scale;
            let placed = figure_matrix([0., lift, along], 0., scale, &footing, 0.);
            let y = |joint| {
                placed
                    .transform_point(worlds[profile.node(joint).unwrap()].translation())
                    .y
            };
            let head = y(StandardBone::Head);
            let foot = y(StandardBone::LeftFoot).max(y(StandardBone::RightFoot));
            if i == 29 {
                assert!(head < height * 0.49, "{name} head at contact {head}");
            }
            inverted |= foot > head + 0.1 * height;
            if let Some(before) = last {
                assert!((along - before).abs() < 0.12, "{name} frame {i}");
            }
            last = Some(along);
            if (15..=44).contains(&i) {
                let low = skinned(&model, &joints, &placed)
                    .iter()
                    .map(|v| v.y)
                    .fold(f32::INFINITY, f32::min);
                assert!(
                    (low - FEET_LIFT_M).abs() < 0.026 * height,
                    "{name} frame {i}: lowest skin {low}"
                );
            }
        }
        assert!(inverted, "{name} must roll, not duck");
        assert!(!anim.rolling());
        assert_eq!(last, Some(0.));
        checked += 1;
    }
    assert!(checked >= 3);
}

#[test]
fn every_party_model_stands_on_its_base_at_its_height_walks_on_it_and_lies_above_it() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let base = [2.0, 0.5, -1.0];
    let floor = base[1] + FEET_LIFT_M;
    let mut checked = 0;
    for (name, entry) in &manifest.characters {
        let height_m = entry.height_m().expect("its species height");
        let Ok(glb) = std::fs::read(models_folder().join(&entry.model)) else {
            continue;
        };
        let model = RiggedModel::from_glb(&glb).expect("the model reads");
        let convention = conventions
            .get(&entry.convention)
            .expect("a known convention");
        let profile = RigProfile::new(&model.rig, convention).expect("the rig matches");
        let footing = footing(&model, &profile);
        let scale = height_m / footing.height;
        let hips_m = profile.hip_height_m() * scale;
        let (mut locals, mut worlds, mut joints) = (Vec::new(), Vec::new(), Vec::new());
        let mut place = |animator: &Animator, now_ms: f64| {
            let pose = animator.pose(&clips, profile.bind_pose(), now_ms);
            profile.pose_locals(&model.rig, &pose, &mut locals);
            model.rig.world_matrices(&locals, &mut worlds);
            model.skin.joint_matrices(&worlds, &mut joints);
            // The page keeps its feet, or its back once fallen, on the base (`ground_lift`).
            let fallen = [AnimState::Death, AnimState::Down, AnimState::Prone];
            let lift = if animator.lie_share() > 0.0 {
                0.0
            } else {
                let fallen = fallen.contains(&animator.state());
                ground_lift(&profile, &worlds, &footing, fallen) * scale
            };
            let lifted = [base[0], base[1] + lift, base[2]];
            let placed = figure_matrix(lifted, 0.7, scale, &footing, animator.lie_share());
            skinned(&model, &joints, &placed)
        };
        let lowest = |points: &[Vec3]| points.iter().map(|point| point.y).fold(f32::MAX, f32::min);
        let highest = |points: &[Vec3]| points.iter().map(|point| point.y).fold(f32::MIN, f32::max);
        let mut animator = Animator::new(&manifest, 0.0);
        animator.update(&manifest, &clips, &standing(None), 0.0);
        let idle = place(&animator, 0.0);
        // Grounded by its foot joints, a sole tilted by the stance may dip a little.
        assert!(
            (lowest(&idle) - floor).abs() < 0.012 * height_m,
            "{name}: feet {} m off the base",
            lowest(&idle) - floor
        );
        let tall = highest(&idle) - lowest(&idle);
        // The combat stance crouches a little below the figure's full height.
        assert!(
            (0.82..1.05).contains(&(tall / height_m)),
            "{name}: {tall} m tall standing, not about {}",
            height_m
        );
        let walking = manifest
            .resolve(AnimState::Walk)
            .and_then(|resolved| match resolved.motion {
                Motion::Clip(clip) => clips[&clip].planted_speed_hip_heights_per_s(),
                Motion::Procedural(_) => None,
            })
            .map(|planted| pace(AnimState::Walk, planted, hips_m, 1.5, &manifest.locomotion));
        animator.update(&manifest, &clips, &standing(walking), 100.0);
        for now_ms in [400.0, 650.0, 900.0, 1150.0] {
            let walked = place(&animator, now_ms);
            let gap = lowest(&walked) - floor;
            assert!(
                gap.abs() < 0.04 * height_m,
                "{name} at {now_ms} ms: its lowest foot is {gap} m off its base"
            );
        }
        let dead = FigureInput {
            pose: Pose::Dead,
            ..standing(None)
        };
        // It falls straight out of its walk: while the step fades a trailing foot may dip into
        // the base, never under the floor; once down it lies on the base's top.
        animator.update(&manifest, &clips, &dead, 2000.0);
        for now_ms in [
            2100.0,
            2250.0,
            2400.0,
            2550.0,
            2700.0,
            2850.0,
            2000.0 + LIE_MS + 50.0,
        ] {
            animator.update(&manifest, &clips, &dead, now_ms);
            let lying = place(&animator, now_ms);
            // It collapses: buckling, its feet stay down rather than float.
            if now_ms <= 2300.0 {
                let gap = lowest(&lying) - floor;
                assert!(
                    gap < 0.06 * height_m,
                    "{name} at {now_ms} ms: its feet float {gap} m as it buckles"
                );
            }
            // With no base disc under it (the smoke-and-wave bases), a trailing foot may dip
            // into the scan's floor, a few centimetres of splats, while it falls.
            let under = if now_ms > 2000.0 + LIE_MS {
                floor - 0.01
            } else {
                base[1] - 0.03
            };
            assert!(
                lowest(&lying) > under,
                "{name} at {now_ms} ms: lying sinks to {} under {under}",
                lowest(&lying)
            );
        }
        let lying = place(&animator, 3000.0);
        assert!(
            highest(&lying) - floor < 0.6 * height_m,
            "{name}: lies flat"
        );
        // Once its fall has played out it rests on the floor: it does not float, and its cloak
        // and gear (thicker than its joints show) sink at most into the scan's floor splats.
        animator.update(&manifest, &clips, &dead, 9000.0);
        let still = place(&animator, 9000.0);
        let gap = lowest(&still) - floor;
        assert!(
            lowest(&still) > base[1] - 0.03 && gap < 0.02 * height_m,
            "{name}: lying {gap} m off the floor"
        );
        checked += 1;
    }
    assert!(checked >= 1, "Maren's model at least is on disk");
}

#[test]
fn every_party_model_s_effects_leave_from_its_hands_in_front_of_it() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let mut checked = 0;
    for (name, entry) in &manifest.characters {
        let height_m = entry.height_m().expect("its species height");
        let Ok(glb) = std::fs::read(models_folder().join(&entry.model)) else {
            continue;
        };
        let model = RiggedModel::from_glb(&glb).expect("the model reads");
        let convention = conventions
            .get(&entry.convention)
            .expect("a known convention");
        let profile = RigProfile::new(&model.rig, convention).expect("the rig matches");
        let footing = footing(&model, &profile);
        let scale = height_m / footing.height;
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        for state in [
            AnimState::Melee,
            AnimState::MeleeHeavy,
            AnimState::Ranged,
            AnimState::Cast,
        ] {
            // Aiming at +X: what it aims at is toward +X, a bow drawn side-on included.
            let heading = std::f32::consts::FRAC_PI_2 + aim_turn(&manifest, state);
            let placed = figure_matrix([0.0; 3], heading, scale, &footing, 0.0);
            let pose = release_pose(&manifest, &clips, profile.bind_pose(), state)
                .expect("the action has a release");
            profile.pose_locals(&model.rig, &pose, &mut locals);
            model.rig.world_matrices(&locals, &mut worlds);
            let anchors = body_anchors(&profile, &worlds, &placed).expect("hands and chest");
            let [forward, up, _] = anchors.release(release_hand(state));
            let height = up - FEET_LIFT_M;
            assert!(
                forward > 0.15 * height_m,
                "{name} {state:?}: its hand is {forward} m in front"
            );
            assert!(
                height > 0.3 * height_m && height < 1.0 * height_m,
                "{name} {state:?}: its hand is {height} m up"
            );
            let chest = anchors.chest[1] - FEET_LIFT_M;
            assert!(
                chest > 0.45 * height_m,
                "{name} {state:?}: its chest is {chest} m up"
            );
        }
        checked += 1;
    }
    assert!(checked >= 1, "Maren's model at least is on disk");
}

#[test]
fn every_party_model_s_name_plate_points_just_over_its_crown() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let mut checked = 0;
    for (name, entry) in &manifest.characters {
        let height_m = entry.height_m().expect("its species height");
        let Ok(glb) = std::fs::read(models_folder().join(&entry.model)) else {
            continue;
        };
        let model = RiggedModel::from_glb(&glb).expect("the model reads");
        let convention = conventions
            .get(&entry.convention)
            .expect("a known convention");
        let profile = RigProfile::new(&model.rig, convention).expect("the rig matches");
        let footing = footing(&model, &profile);
        let scale = height_m / footing.height;
        let placed = figure_matrix([0.0; 3], 0.0, scale, &footing, 0.0);
        let (mut locals, mut worlds) = (Vec::new(), Vec::new());
        // Standing at ease, as between actions.
        let pose = clips["combat_idle"].sample(0.0, true);
        profile.pose_locals(&model.rig, &pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        let anchors = body_anchors(&profile, &worlds, &placed).expect("the head");
        // Over its posed head (a crouched stance is lower than its full height), a skull and a
        // hand's breadth over the head bone, and never far over the figure's full height.
        let plate = crate::figures::label_over_head(anchors.head, footing.crown * scale)[1];
        let over_head = plate - anchors.head[1];
        assert!(
            (0.2..0.5).contains(&over_head) && plate < height_m + 0.2,
            "{name}: its plate points {plate:.2} m up, {over_head:.2} m over its head bone",
        );
        checked += 1;
    }
    assert!(checked >= 1, "Maren's model at least is on disk");
}

/// The highest less the lowest point of `points`.
fn tall(points: &[Vec3]) -> f32 {
    let (low, high) = points
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), point| {
            (low.min(point.y), high.max(point.y))
        });
    high - low
}

#[test]
fn every_party_model_is_drawn_its_species_height_as_a_picture_of_its_size_is() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let mut checked = 0;
    for (name, entry) in &manifest.characters {
        let height_m = entry.height_m().expect("its species height");
        let Ok(glb) = std::fs::read(models_folder().join(&entry.model)) else {
            continue;
        };
        let model = RiggedModel::from_glb(&glb).expect("the model reads");
        let convention = conventions
            .get(&entry.convention)
            .expect("a known convention");
        let profile = RigProfile::new(&model.rig, convention).expect("the rig matches");
        let footing = footing(&model, &profile);
        let scale = height_m / footing.height;
        let placed = figure_matrix([0.0; 3], 0.0, scale, &footing, 0.0);
        let (mut worlds, mut joints) = (Vec::new(), Vec::new());
        // Drawn in its bind pose, skinned as the page's shader skins it.
        let rest: Vec<_> = (0..model.rig.len())
            .map(|node| model.rig.rest(node))
            .collect();
        model.rig.world_matrices(&rest, &mut worlds);
        model.skin.joint_matrices(&worlds, &mut joints);
        let drawn = tall(&skinned(&model, &joints, &placed));
        let expected = entry.height_m().expect("the figure's height");
        assert!(
            (drawn / expected - 1.0).abs() < 0.05,
            "{name}: drawn {drawn} m, expected {expected} m"
        );
        // A picture of a human (or species-less monster) of its size stands the same height
        // (`sprites::add_sprite`).
        if entry.species.as_deref().is_none_or(|s| s == "human") {
            let picture = crate::figures::height_m(entry.size);
            assert!(
                (drawn / picture - 1.0).abs() < 0.05,
                "{name}: drawn {drawn} m, a picture of its size {picture} m"
            );
        }
        // In its combat stance it stands a little under that: knees soft, hips at least 0.88
        // of their standing height (the clips' upright floor), never a kneel.
        let mut animator = Animator::new(&manifest, 0.0);
        animator.update(&manifest, &clips, &standing(None), 0.0);
        let pose = animator.pose(&clips, profile.bind_pose(), 0.0);
        let mut locals = Vec::new();
        profile.pose_locals(&model.rig, &pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        model.skin.joint_matrices(&worlds, &mut joints);
        let stance = tall(&skinned(&model, &joints, &placed));
        assert!(
            (0.84..0.95).contains(&(stance / drawn)),
            "{name}: {stance} m in its stance, {drawn} m standing"
        );
        checked += 1;
    }
    assert!(checked >= 1, "Maren's model at least is on disk");
}

#[test]
fn every_style_class_and_species_resolves_and_paces_without_foot_skating() {
    let manifest = manifest();
    let clips = clips(&manifest);

    // Every closed SRD class, species, and style has a complete entry in the shipped manifest.
    for class in SrdClass::ALL {
        assert!(
            manifest.class_styles.contains_key(class.key()),
            "missing class_styles entry for {}",
            class.key()
        );
    }
    for species in SrdSpecies::ALL {
        assert!(
            manifest.species_locomotion.contains_key(species.key()),
            "missing species_locomotion entry for {}",
            species.key()
        );
    }
    for style in AnimStyle::ALL {
        assert!(
            manifest.styles.contains_key(style.key()),
            "missing styles entry for {}",
            style.key()
        );
    }

    // Key style-specific defenses and attacks replace the old hurt/melee fallbacks.
    let knight = AnimProfile {
        anim_style: Some("heavy_knight".to_owned()),
        ..AnimProfile::default()
    };
    let berserker = AnimProfile {
        anim_style: Some("berserker".to_owned()),
        ..AnimProfile::default()
    };
    let rogue = AnimProfile {
        anim_style: Some("rogue_prowl".to_owned()),
        ..AnimProfile::default()
    };
    assert_eq!(
        manifest
            .resolve_for(&knight, AnimState::Parry, 0)
            .expect("knight parry")
            .motion,
        Motion::Clip("shield_block".to_owned())
    );
    assert_eq!(
        manifest
            .resolve_for(&berserker, AnimState::Parry, 0)
            .expect("berserker parry")
            .motion,
        Motion::Clip("two_hand_parry".to_owned())
    );
    assert_eq!(
        manifest
            .resolve_for(&rogue, AnimState::Dodge, 0)
            .expect("rogue dodge")
            .motion,
        Motion::Clip("roll_dodge".to_owned())
    );
    assert_eq!(
        manifest
            .resolve_for(&AnimProfile::default(), AnimState::Thrown, 0)
            .expect("base thrown")
            .motion,
        Motion::Clip("throw_weapon".to_owned())
    );

    // Every locomotion clip and species pace_scale keeps feet synced to floor speed, and plays
    // at 0.8-1.25x its authored rate for every Medium hero's hips (0.74-1.03 m): never a 3x
    // scurry.
    let [shortest_ms, longest_ms] = manifest.locomotion.square_ms;
    for species in SrdSpecies::ALL {
        let profile = AnimProfile {
            species_id: Some(species.key().to_owned()),
            ..AnimProfile::default()
        };
        for hip_height_m in [0.74, 0.82, 0.93, 1.03] {
            for squares in [1, 4] {
                let paced =
                    move_pace_for(&manifest, &clips, &profile, hip_height_m, squares, 1.524)
                        .expect("every species paces walk and run");
                assert!(
                    (0.8..=1.25).contains(&paced.rate),
                    "{} hips {hip_height_m} ({squares} sq): plays at {}x",
                    species.key(),
                    paced.rate
                );
            }
        }
    }
    for species in SrdSpecies::ALL {
        let profile = AnimProfile {
            species_id: Some(species.key().to_owned()),
            ..AnimProfile::default()
        };
        for squares in [1, 2, 4] {
            let paced = move_pace_for(&manifest, &clips, &profile, 0.9, squares, 1.5)
                .expect("every species paces walk and run");
            assert!(
                (shortest_ms..=longest_ms).contains(&paced.step_ms),
                "{} ({squares} sq): step_ms {} out of range",
                species.key(),
                paced.step_ms
            );
            let resolved = manifest
                .resolve_for(&profile, paced.state, 0)
                .expect("locomotion resolves");
            let Motion::Clip(clip_id) = resolved.motion else {
                panic!("locomotion must resolve to a clip");
            };
            let planted = clips[&clip_id]
                .planted_speed_hip_heights_per_s()
                .expect("locomotion clip has planted speed");
            let clip_mps = paced.rate * planted * 0.9;
            let figure_mps = 1.5 / (paced.step_ms as f32 / 1000.0);
            assert!(
                (clip_mps - figure_mps).abs() < 1e-3,
                "{} {clip_id}: {clip_mps} vs {figure_mps}",
                species.key()
            );
        }
    }

    let steps = [3, 5, 7].map(|squares| {
        move_pace_for(
            &manifest,
            &clips,
            &AnimProfile::default(),
            0.82,
            squares,
            1.524,
        )
        .expect("the figure runs")
        .step_ms
    });
    assert!(
        steps[0] > steps[1] * 1.05 && steps[1] > steps[2] * 1.05,
        "{steps:?}"
    );

    // Heavy species pace slower than nimble species.
    let goliath = AnimProfile {
        species_id: Some("goliath".to_owned()),
        ..AnimProfile::default()
    };
    let elf = AnimProfile {
        species_id: Some("elf".to_owned()),
        ..AnimProfile::default()
    };
    assert!(manifest.pace_scale_for(&goliath) < 1.0);
    assert!(manifest.pace_scale_for(&elf) > 1.0);

    // Animator deterministically cycles variant pools with act_variant and matches action_ms_for.
    let mut monk = Animator::with_profile(
        &manifest,
        AnimProfile {
            class_id: Some("monk".to_owned()),
            species_id: Some("elf".to_owned()),
            anim_style: None,
        },
        0.0,
    );
    monk.act_variant(AnimState::Melee, 100.0, 0);
    let first = monk.update(&manifest, &clips, &standing(None), 110.0);
    assert_eq!(
        first[0].resolved.motion,
        Motion::Clip("martial_combo".to_owned())
    );
    monk.act_variant(AnimState::Melee, 3000.0, 1);
    let second = monk.update(&manifest, &clips, &standing(None), 3010.0);
    assert_eq!(
        second[0].resolved.motion,
        Motion::Clip("roundhouse_kick".to_owned())
    );

    // Every style's offensive actions produce valid durations and release poses on Maren.
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let maren = &manifest.characters["maren"];
    let glb = std::fs::read(models_folder().join(&maren.model)).expect("maren glb");
    let model = RiggedModel::from_glb(&glb).expect("maren reads");
    let convention = conventions
        .get(&maren.convention)
        .expect("mixamo convention");
    let rig_profile = RigProfile::new(&model.rig, convention).expect("maren profile");
    for style in AnimStyle::ALL {
        let profile = AnimProfile {
            anim_style: Some(style.key().to_owned()),
            ..AnimProfile::default()
        };
        for state in [
            AnimState::Melee,
            AnimState::MeleeHeavy,
            AnimState::Critical,
            AnimState::Cast,
            AnimState::Ranged,
            AnimState::Thrown,
            AnimState::Parry,
            AnimState::Dodge,
        ] {
            for variant in 0..3 {
                let played = action_ms_for(&manifest, &clips, &profile, state, variant)
                    .expect("style action has duration");
                assert!(
                    (500.0..=2500.0).contains(&played),
                    "{} {state:?} v{variant} played {played} ms",
                    style.key()
                );
                let rel = release_ms_for(&manifest, &profile, state, variant);
                assert!(
                    rel < played,
                    "{} {state:?} v{variant}: release {rel} >= played {played}",
                    style.key()
                );
                if matches!(
                    state,
                    AnimState::Melee
                        | AnimState::MeleeHeavy
                        | AnimState::Critical
                        | AnimState::Cast
                        | AnimState::Ranged
                        | AnimState::Thrown
                ) {
                    assert!(
                        release_pose_for(
                            &manifest,
                            &clips,
                            rig_profile.bind_pose(),
                            &profile,
                            state,
                            variant,
                            IkBackend::default().solver(),
                        )
                        .is_some(),
                        "{} {state:?} v{variant} missing release pose",
                        style.key()
                    );
                }
            }
        }
    }
}

/// The crown-to-sole height of `model` skinned in `worlds` (its joints' world matrices), in
/// its own units: every vertex through its weighted joint matrices, as the shader skins it.
fn skinned_height(model: &RiggedModel, worlds: &[Mat4]) -> f32 {
    let mut joints = Vec::new();
    model.skin.joint_matrices(worlds, &mut joints);
    let (mut lowest, mut highest) = (f32::MAX, f32::MIN);
    let mesh = &model.mesh;
    for ((position, slots), weights) in mesh.positions.iter().zip(&mesh.joints).zip(&mesh.weights) {
        let point = Vec3::from_array(*position);
        let mut y = 0.0;
        for (slot, weight) in slots.iter().zip(weights) {
            y += weight * Mat4(joints[usize::from(*slot)]).transform_point(point).y;
        }
        lowest = lowest.min(y);
        highest = highest.max(y);
    }
    highest - lowest
}

#[test]
fn an_uploaded_hero_reported_small_without_a_species_stands_at_its_authored_height() {
    use crate::models::custom_model_height_m;
    use crate::wire::CreatureSize;
    let small = crate::figures::heights().size_m(CreatureSize::Small);
    assert_eq!(
        custom_model_height_m(None, CreatureSize::Small, small, 1.95),
        1.95
    );
    assert_eq!(
        custom_model_height_m(Some(1.4), CreatureSize::Medium, 1.75, 1.95),
        1.4
    );
    // A centimetre export is not metres: it stands at its size.
    assert_eq!(
        custom_model_height_m(None, CreatureSize::Medium, 1.75, 180.0),
        1.75
    );
    // A Large ogre exported at human height is scaled up to its size.
    assert_eq!(
        custom_model_height_m(None, CreatureSize::Large, 2.8, 1.8),
        2.8
    );
}

#[test]
fn every_built_in_and_uploaded_rig_stands_its_exact_height_crown_to_sole() {
    use crate::models::custom_model_height_m;
    use crate::wire::CreatureSize;
    let manifest = manifest();
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join("skeletons.json")).expect("the conventions"),
    )
    .expect("the conventions read");
    let mixamo = conventions.get("mixamo").expect("mixamo");
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    // (file, built-in character id or None for an upload, its authored height in metres)
    let rigs = [
        (
            "assets/battle/models/kaelen/kaelen-rigged.glb",
            Some("kaelen"),
            1.8,
        ),
        (
            "assets/battle/models/lyra/lyra-rigged.glb",
            Some("lyra"),
            1.7,
        ),
        ("scratch/alpha154-samples/bram-z-rigged.glb", None, 1.95),
        ("scratch/alpha154-clips/charged_slash-242.glb", None, 1.7),
    ];
    let mut measured = 0;
    for (file, character, authored_m) in rigs {
        let path = repository.join(file);
        // The uploaded samples live in the untracked scratch folder: measured where present.
        if character.is_none() && !path.is_file() {
            eprintln!("{file} is not on disk; its upload height is not measured");
            continue;
        }
        let model = RiggedModel::from_glb(&std::fs::read(&path).expect("the rig")).expect(file);
        let profile = RigProfile::new(&model.rig, mixamo).expect(file);
        let standing = footing(&model, &profile);
        let target_m = match character {
            Some(id) => manifest.characters[id].height_m().expect("its height"),
            // The live battle reports every hero Small with no species.
            None => custom_model_height_m(
                None,
                CreatureSize::Small,
                crate::figures::heights().size_m(CreatureSize::Small),
                standing.height,
            ),
        };
        if character.is_none() {
            assert!(
                (target_m - authored_m).abs() <= 0.02 * authored_m,
                "{file} stands {target_m} m, authored {authored_m} m"
            );
        }
        assert!(
            (1.55..=1.95 + 1e-3).contains(&target_m),
            "{file}: {target_m} m"
        );
        let scale = target_m / standing.height;
        // Its bind pose, and its bind pose played back through the retarget.
        let rest: Vec<_> = (0..model.rig.len())
            .map(|node| model.rig.rest(node))
            .collect();
        let mut locals = Vec::new();
        profile.pose_locals(&model.rig, profile.bind_pose(), &mut locals);
        for pose in [rest, locals] {
            let mut worlds = Vec::new();
            model.rig.world_matrices(&pose, &mut worlds);
            let stands_m = skinned_height(&model, &worlds) * scale;
            assert!(
                (stands_m - target_m).abs() <= 0.02 * target_m,
                "{file} stands {stands_m} m crown to sole, wants {target_m} m"
            );
        }
        measured += 1;
    }
    assert!(measured >= 2, "the built-in rigs are always measured");
}

#[test]
fn arriving_on_a_shared_square_does_not_displace_the_fallen_figure() {
    use crate::motion::{Walk, around_occupied};
    let at = [2., 1., 3.];
    let body = Walk::still(at);
    for (dx, dz) in [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)] {
        let start = [at[0] + dx * 1.524, at[1], at[2] + dz * 1.524];
        let end = [at[0] - dx * 1.524, at[1], at[2] - dz * 1.524];
        let mut route = [at, end];
        around_occupied(start, &mut route, &[true, false], 0.6);
        let past = Walk::along(start, &route, 0.).paced(400.);
        let onto = Walk::along(start, &[at], 0.).paced(400.);
        let beside = past.at(400.);
        assert!((beside[0] - at[0]).hypot(beside[2] - at[2]) > 0.59);
        assert_eq!(past.destination(), end);
        assert_eq!(onto.destination(), at);
        for i in 0..=20 {
            let now = f64::from(i) * 50.;
            let neighbours = [onto.at(now), past.at(now)];
            let base = body.at(now);
            for projected in neighbours {
                for pose in [Pose::Down, Pose::Prone, Pose::Dead] {
                    let position = crate::models::ground_base(pose, base, projected);
                    assert_eq!(
                        position, at,
                        "{pose:?} at {now} ms with others at {neighbours:?}"
                    );
                }
                // The walker still gets its own projected stride and contact step.
                assert_eq!(
                    crate::models::ground_base(Pose::Standing, base, projected),
                    projected
                );
            }
        }
    }
}

#[test]
fn a_fall_to_the_floor_holds_its_last_frame_and_never_loops_back_to_standing() {
    let manifest = manifest();
    let mut checked = 0;
    for state in [AnimState::Down, AnimState::Death] {
        let mut entry = manifest.states.get(&state);
        while let Some(StateEntry::Fallback(next)) = entry {
            entry = manifest.states.get(next);
        }
        let ids = match entry {
            Some(StateEntry::Clip(id)) => vec![id.clone()],
            Some(StateEntry::Clips(ids)) => ids.clone(),
            _ => Vec::new(),
        };
        for id in ids {
            assert!(manifest.clips[&id].hold, "{state:?} plays {id} looping");
            checked += 1;
        }
    }
    assert!(checked >= 2, "down and death play a clip");
}

/// `bone`'s fold about its hinge `axis` (degrees, positive the natural fold): the turn's part
/// about the axis, with `w >= 0`.
fn hinge_fold_deg(pose: &StandardPose, bone: StandardBone, axis: Vec3) -> f32 {
    let turn = pose.rotation(bone);
    let sign = if turn.w < 0.0 { -1.0 } else { 1.0 };
    let along = Vec3::new(turn.x, turn.y, turn.z).dot(axis) * sign;
    (2.0 * along.atan2(turn.w * sign)).to_degrees()
}

#[test]
fn no_knee_or_elbow_in_any_shipped_clip_bends_backwards_before_or_after_the_runtime_guard() {
    // A knee folds its shin back about +X (the standard frame's left), so the knee stands forward
    // of the hip-ankle line; a forearm folds forward about -Y (left) or +Y (right). Negative is a
    // joint bent backwards. The runtime guard keeps each hinge's fold and drops the rest.
    let hinges = [
        (
            StandardBone::LeftLowerLeg,
            Vec3::new(1.0, 0.0, 0.0),
            KNEE_MAX_FLEXION_DEG,
        ),
        (
            StandardBone::RightLowerLeg,
            Vec3::new(1.0, 0.0, 0.0),
            KNEE_MAX_FLEXION_DEG,
        ),
        (
            StandardBone::LeftLowerArm,
            Vec3::new(0.0, -1.0, 0.0),
            ELBOW_MAX_FLEXION_DEG,
        ),
        (StandardBone::RightLowerArm, Vec3::UP, ELBOW_MAX_FLEXION_DEG),
    ];
    let folder = models_folder().join("clips");
    let mut checked = 0;
    for entry in std::fs::read_dir(&folder).expect("the clips folder") {
        let path = entry.expect("a clip entry").path();
        if !path.to_string_lossy().ends_with(".clip.json") {
            continue;
        }
        let clip =
            StandardClip::from_json(&std::fs::read(&path).expect("a clip")).expect("a clip reads");
        // Experimental motion imports are exposed only in the creator. Their raw frames
        // have not been cleaned up. Every displayed preview must still pass the same guard.
        // Use the manifest naming convention of the file. Some experimental
        // exports retain the generator's internal id (for example jog-s101).
        let preview = path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with("preview_"));
        let frames = (clip.duration_s() / clip.frame_s()).round() as usize + 1;
        for frame in 0..frames {
            let pose = clip.sample(frame as f32 * clip.frame_s(), false);
            for (backend, (bone, axis, most_deg)) in IK_BACKENDS
                .into_iter()
                .flat_map(|backend| hinges.map(|hinge| (backend, hinge)))
            {
                let mut guarded = pose.clone();
                backend.solver().enforce_limits(&mut guarded);
                let fold = hinge_fold_deg(&pose, bone, axis);
                let kept = hinge_fold_deg(&guarded, bone, axis);
                if !preview {
                    assert!(
                        (-2.0..=most_deg + 0.01).contains(&fold),
                        "{}: {bone:?} folds {fold:.1} deg at frame {frame}",
                        clip.id()
                    );
                }
                assert!(
                    (0.0..=most_deg).contains(&kept)
                        && (kept - fold.clamp(0.0, most_deg)).abs() < 0.02,
                    "{} {backend:?}: guarded {bone:?} folds {kept:.2} for {fold:.2} at {frame}",
                    clip.id()
                );
            }
        }
        checked += usize::from(!preview);
    }
    assert_eq!(checked, 29, "every shipped clip checked");
    if let Some(db) = crate::performance::library().expect("valid embedded motions") {
        for entry in db.entries() {
            for pose in entry.clip(df_anim::MotionFit::WholeBody).poses() {
                for backend in IK_BACKENDS {
                    let mut guarded = pose.clone();
                    backend.solver().enforce_limits(&mut guarded);
                    for (bone, axis, ceiling) in hinges {
                        let kept = hinge_fold_deg(&guarded, bone, axis);
                        assert!(
                            (0.0..=ceiling).contains(&kept),
                            "{} {:?} {kept}",
                            entry.record().id,
                            bone
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_still_figure_s_hovering_foot_is_planted_with_its_knee_forward() {
    let manifest = manifest();
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("the conventions"),
    )
    .expect("the conventions read");
    let maren = &manifest.characters["maren"];
    let model = RiggedModel::from_glb(&std::fs::read(models_folder().join(&maren.model)).unwrap())
        .expect("maren reads");
    let profile = RigProfile::new(&model.rig, conventions.get(&maren.convention).unwrap()).unwrap();
    let footing = footing(&model, &profile);
    let clip = StandardClip::from_json(
        &std::fs::read(models_folder().join("clips/combat_idle.clip.json")).unwrap(),
    )
    .unwrap();
    // Maren's own leg lengths under the bought combat stance leave her right foot hovering.
    let pose = clip.sample(0.0, false);
    for backend in IK_BACKENDS {
        let mut locals = Vec::new();
        let mut worlds = Vec::new();
        profile.pose_locals(&model.rig, &pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        let low = |worlds: &[Mat4], foot, toes| {
            [foot, toes]
                .map(|bone| worlds[profile.node(bone).unwrap()].translation().y)
                .into_iter()
                .fold(f32::MAX, f32::min)
        };
        let feet = |worlds: &[Mat4]| {
            (
                low(worlds, StandardBone::LeftFoot, StandardBone::LeftToes),
                low(worlds, StandardBone::RightFoot, StandardBone::RightToes),
            )
        };
        let (left, right) = feet(&worlds);
        let hover = right - left;
        assert!(
            hover > 0.005 * footing.height && hover < 0.02 * footing.height,
            "the right foot hovers {hover} of {}",
            footing.height
        );

        plant_standing_feet(
            backend.solver(),
            &model.rig,
            &profile,
            &mut locals,
            &mut worlds,
            &footing,
        );

        let (left, right) = feet(&worlds);
        assert!(
            (right - left).abs() < 0.001 * footing.height,
            "planted feet {left} {right}"
        );
        let at = |bone| worlds[profile.node(bone).unwrap()].translation();
        let (hip, knee, ankle) = (
            at(StandardBone::RightUpperLeg),
            at(StandardBone::RightLowerLeg),
            at(StandardBone::RightFoot),
        );
        let line = (ankle - hip).normalized().unwrap();
        let off = (knee - hip) - line * (knee - hip).dot(line);
        let front = profile.bone_front(StandardBone::Hips, &worlds).unwrap();
        assert!(
            off.dot(front) > 0.0,
            "{backend:?}: the planted knee bends backwards"
        );
    }
}

/// The bone's turn from `from` to `to` as a rotation vector (axis times radians), shortest way.
fn turn_vector(from: Quat, to: Quat) -> Vec3 {
    let mut turn = to * from.inverse();
    if turn.w < 0.0 {
        turn = Quat {
            x: -turn.x,
            y: -turn.y,
            z: -turn.z,
            w: -turn.w,
        };
    }
    let axis = Vec3::new(turn.x, turn.y, turn.z);
    let sin = axis.length();
    if sin <= 1e-9 {
        return Vec3::ZERO;
    }
    axis * (2.0 * sin.atan2(turn.w.min(1.0)) / sin)
}

/// An idle plays for minutes, so it must be calm and loop without a kink: for every style's
/// idle clip (and `axe_stance` and `combat_idle` by name) the arms swing within 18 degrees, no
/// bone steps more than 2.5 degrees a frame (the wrap included), and across the wrap no bone's
/// step changes by more than a degree (C1: no velocity kink where the loop closes).
#[test]
fn every_idle_is_a_calm_smooth_loop() {
    const ARM_SPAN_DEG: f32 = 18.0;
    const MOST_STEP_DEG: f32 = 2.5;
    const SEAM_KINK_DEG: f32 = 1.0;
    let manifest = manifest();
    let clips = clips(&manifest);
    let mut idles: BTreeSet<String> = ["axe_stance", "combat_idle"].map(str::to_owned).into();
    let profiles = manifest.styles.keys().map(|style| AnimProfile {
        anim_style: Some(style.clone()),
        ..AnimProfile::default()
    });
    for profile in profiles.chain([AnimProfile::default()]) {
        if let Some(Resolved {
            motion: Motion::Clip(id),
            ..
        }) = manifest.resolve_for(&profile, AnimState::Idle, 0)
        {
            idles.insert(id);
        }
    }
    let arms = [
        StandardBone::RightUpperArm,
        StandardBone::RightLowerArm,
        StandardBone::LeftUpperArm,
        StandardBone::LeftLowerArm,
    ];
    let mut failures = Vec::new();
    for id in &idles {
        let clip = &clips[id];
        let count = (clip.duration_s() / clip.frame_s()).round() as usize + 1;
        let frames: Vec<StandardPose> = (0..count)
            .map(|frame| clip.sample(frame as f32 * clip.frame_s(), false))
            .collect();
        for bone in StandardBone::ALL {
            let turns: Vec<Quat> = frames.iter().map(|pose| pose.rotation(bone)).collect();
            if arms.contains(&bone) {
                let span = turns
                    .iter()
                    .flat_map(|a| turns.iter().map(move |b| a.angle_to(*b)))
                    .fold(0.0, f32::max)
                    .to_degrees();
                if span > ARM_SPAN_DEG {
                    failures.push(format!("{id} {bone:?} swings {span:.1} deg"));
                }
            }
            for (frame, pair) in turns.windows(2).enumerate() {
                let step = pair[0].angle_to(pair[1]).to_degrees();
                if step > MOST_STEP_DEG {
                    failures.push(format!("{id} {bone:?} f{frame} steps {step:.2} deg"));
                }
            }
            // The last frame repeats the first: the step into it and the step out of the first
            // are the steps either side of the wrap.
            let into = turn_vector(turns[count - 2], turns[count - 1]);
            let out = turn_vector(turns[0], turns[1]);
            let kink = (out - into).length().to_degrees();
            if kink > SEAM_KINK_DEG {
                failures.push(format!("{id} {bone:?} kinks {kink:.2} deg at the wrap"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "restless idles:
{}",
        failures.join(
            "
"
        )
    );
}

/// Every switch, an interrupt mid-switch included, starts from the pose on screen: the pose a
/// millisecond before a switch and at it differ by no more than the motion of a millisecond
/// (never a pop to another pose), from idle through walk, run, melee, cast, parry, dodge, hurt,
/// a fall and back up.
#[test]
fn every_switch_and_interrupt_keeps_the_pose_on_screen() {
    let manifest = manifest();
    let clips = clips(&manifest);
    let bind = StandardPose::REST;
    let mut animator = Animator::new(&manifest, 0.0);
    animator.update(&manifest, &clips, &standing(None), 0.0);
    let walk = Pace {
        state: AnimState::Walk,
        step_ms: 700.0,
        rate: 1.0,
    };
    let run = Pace {
        state: AnimState::Run,
        step_ms: 450.0,
        rate: 1.0,
    };
    let down = FigureInput {
        pose: Pose::Down,
        ..standing(None)
    };
    // (when, the figure's input, an act begun then), each 60-90 ms after the last: every switch
    // lands while the one before it is still settling.
    let steps: [(f64, FigureInput, Option<AnimState>); 11] = [
        (100.0, standing(Some(walk)), None),
        (170.0, standing(Some(run)), None),
        (240.0, standing(None), Some(AnimState::Melee)),
        (320.0, standing(None), Some(AnimState::Cast)),
        (390.0, standing(None), Some(AnimState::Parry)),
        (460.0, standing(None), Some(AnimState::Dodge)),
        (
            530.0,
            FigureInput {
                flash: 1.0,
                ..standing(None)
            },
            Some(AnimState::Hurt),
        ),
        (3000.0, standing(Some(walk)), None),
        (3070.0, down, None),
        (6000.0, standing(None), None),
        (6080.0, standing(Some(walk)), None),
    ];
    let mut switches = 0;
    for (at_ms, input, act) in steps {
        let before = animator.pose(&clips, &bind, at_ms - 1.0);
        if let Some(state) = act {
            animator.act(state, at_ms);
        }
        switches += animator.update(&manifest, &clips, &input, at_ms).len();
        let after = animator.pose(&clips, &bind, at_ms);
        for bone in StandardBone::ALL {
            let pop = before
                .rotation(bone)
                .angle_to(after.rotation(bone))
                .to_degrees();
            assert!(
                pop < 3.0,
                "at {at_ms} ms ({:?}) {bone:?} pops {pop:.1} deg",
                animator.state()
            );
        }
    }
    assert!(switches >= 10, "the walk-through switched {switches} times");
}

#[test]
fn each_figure_breathes_on_its_own_phase() {
    let ids = ["hero-1", "hero-2", "bandit_3", "scout_1", "wren"];
    let phases = ids.map(idle_phase_ms);
    assert_eq!(phases, ids.map(idle_phase_ms), "the phase is deterministic");
    for phase in phases {
        assert!((0.0..4000.0).contains(&phase), "{phase} is out of range");
    }
    let distinct: BTreeSet<u64> = phases.iter().map(|phase| *phase as u64).collect();
    assert_eq!(
        distinct.len(),
        ids.len(),
        "figures share a phase: {phases:?}"
    );
}

#[test]
fn the_free_arm_folds_at_contact_and_releases_after_the_swing() {
    let mut p = StandardPose::REST;
    crate::animator::balance_strike(&mut p, 0.);
    assert_eq!(p.rotation(StandardBone::RightHand), Quat::IDENTITY);
    assert!(
        p.rotation(StandardBone::LeftLowerArm)
            .angle_to(Quat::IDENTITY)
            > 0.65
    );
    for t in [-0.6, 0.7] {
        let mut p = StandardPose::REST;
        crate::animator::balance_strike(&mut p, t);
        assert_eq!(p, StandardPose::REST);
    }
}

#[test]
fn portraits_begin_on_their_own_card_with_distinct_arms_and_planted_feet() {
    use StandardBone::*;
    let mut starts: Vec<StandardPose> = Vec::new();
    for id in [
        "hero_archer",
        "hero_fighter",
        "goblin_1",
        "goblin_2",
        "ogre_3",
    ] {
        let mut a = Animator::new(&manifest(), 0.);
        let mut hidden = StandardPose::REST;
        a.portrait(&mut hidden, id, true, true, false, 0.);
        assert_eq!(hidden, StandardPose::REST);
        let mut previous: Option<StandardPose> = None;
        for frame in 0..=54 {
            let mut p = StandardPose::REST;
            a.portrait(&mut p, id, true, true, true, 3600. + f64::from(frame) * 33.);
            assert_eq!(p.hips_travel(), Vec3::ZERO);
            for joint in [LeftFoot, RightFoot, LeftUpperLeg, RightUpperLeg] {
                assert_eq!(p.rotation(joint), Quat::IDENTITY);
            }
            for elbow in [LeftLowerArm, RightLowerArm] {
                let q = p.rotation(elbow);
                assert!((0.30..2.50).contains(&q.angle_to(Quat::IDENTITY)));
                assert!(q.y * if elbow == LeftLowerArm { -1. } else { 1. } > 0.);
            }
            if let Some(last) = previous {
                for joint in [
                    RightUpperArm,
                    LeftUpperArm,
                    RightLowerArm,
                    LeftLowerArm,
                    Head,
                ] {
                    assert!(last.rotation(joint).angle_to(p.rotation(joint)) < 0.11);
                }
            } else {
                for prior in &starts {
                    assert!(
                        [RightLowerArm, LeftLowerArm, RightUpperArm]
                            .iter()
                            .any(|&bone| prior.rotation(bone).angle_to(p.rotation(bone)) > 0.24)
                    );
                }
                starts.push(p.clone());
            }
            if frame == 24 {
                assert!(
                    starts
                        .last()
                        .unwrap()
                        .rotation(Head)
                        .angle_to(p.rotation(Head))
                        > 0.07
                );
            }
            previous = Some(p);
        }
        let mut victory = StandardPose::REST;
        a.portrait(&mut victory, id, false, true, true, 6500.);
        let mut salute = StandardPose::REST;
        a.portrait(&mut salute, id, false, true, true, 7300.);
        assert!(salute.rotation(RightLowerArm).angle_to(Quat::IDENTITY) > 1.25);
        assert!(salute.rotation(LeftUpperArm).angle_to(Quat::IDENTITY) > 1.);
        assert!(
            victory
                .rotation(RightLowerArm)
                .angle_to(salute.rotation(RightLowerArm))
                > 0.55
        );
    }
}

#[test]
fn guard_follows_gear_even_before_the_action_starts() {
    use df_rig::WeaponClass;
    if crate::performance::library()
        .expect("valid performance pack")
        .is_none()
    {
        return;
    }
    let mut actor = Animator::new(&manifest(), 0.);
    assert_eq!(actor.perform(Some(WeaponClass::Bow)), Some("bow__guard"));
    assert_eq!(
        actor.perform(Some(WeaponClass::Thrown)),
        Some("thrown__guard")
    );
    assert_eq!(actor.state(), AnimState::Idle);
}

#[test]
fn hit_recoil_is_temporary_and_leaves_the_feet_planted() {
    let mut actor = Animator::new(&manifest(), 0.);
    actor.act_variant(AnimState::Hurt, 0., 1);
    actor.update(
        &manifest(),
        &clips(&manifest()),
        &FigureInput {
            flash: 1.,
            ..standing(None)
        },
        0.,
    );
    assert_eq!(actor.state(), AnimState::Hurt);
    let mut pose = StandardPose::REST;
    actor.track(&mut pose, &StandardPose::REST, None, false, 125.);
    assert!(pose.rotation(StandardBone::Chest).angle_to(Quat::IDENTITY) > 0.08);
    assert!(pose.hips_travel().z < -0.10);
    for (thigh, ankle) in [
        (StandardBone::LeftUpperLeg, StandardBone::LeftFoot),
        (StandardBone::RightUpperLeg, StandardBone::RightFoot),
    ] {
        let leg = pose.rotation(thigh);
        assert!((leg * pose.rotation(ankle)).angle_to(Quat::IDENTITY) < 0.001);
        let end = pose.hips_travel() + leg.rotate(Vec3::new(0., -0.5, 0.));
        assert!((end - Vec3::new(0., -0.5, 0.)).length() < 0.001);
    }
    let mut relaxed = StandardPose::REST;
    actor.track(&mut relaxed, &StandardPose::REST, None, false, 700.);
    assert_eq!(relaxed.hips_travel(), StandardPose::REST.hips_travel());
    assert!(
        relaxed
            .rotation(StandardBone::Chest)
            .angle_to(Quat::IDENTITY)
            < 0.001
    );
}

#[test]
fn guard_chest_tracks_a_target_even_when_the_head_is_already_aligned() {
    use StandardBone::{Chest, Head, Neck, Spine, UpperChest};
    let mut actor = Animator::new(&manifest(), 0.);
    for frame in 0..12 {
        let mut pose = StandardPose::REST;
        pose.turn(Chest, Quat::from_axis_angle(Vec3::UP, -0.6));
        pose.turn(Head, Quat::from_axis_angle(Vec3::UP, 0.6));
        actor.track(
            &mut pose,
            &StandardPose::REST,
            Some([0., 0., 2.]),
            false,
            f64::from(frame) * 33.,
        );
        if frame == 11 {
            let torso = pose.rotation(Spine) * pose.rotation(Chest) * pose.rotation(UpperChest);
            let face = torso * pose.rotation(Neck) * pose.rotation(Head);
            assert!(torso.angle_to(Quat::IDENTITY) < 0.01);
            assert!(face.angle_to(Quat::IDENTITY) < 0.01);
        }
    }
}

#[test]
fn equipped_performance_hits_the_feed_release_on_the_fitted_frame() {
    use df_rig::WeaponClass;
    let Some(db) = crate::performance::library().expect("valid performance pack") else {
        assert!(!models_folder().join("motions.json").exists());
        return;
    };
    let manifest = manifest();
    let clips = clips(&manifest);
    for (class, state, expected) in [
        (
            Some(WeaponClass::Dagger),
            AnimState::Melee,
            "dagger__strike_left_to_right",
        ),
        (
            Some(WeaponClass::OneHandedBlade),
            AnimState::Melee,
            "one_handed_blade__strike_left_to_right",
        ),
        (Some(WeaponClass::Thrown), AnimState::Melee, "thrust"),
        (None, AnimState::Melee, "unarmed__jab"),
        (
            Some(WeaponClass::Wand),
            AnimState::Cast,
            "wand__circle_cast",
        ),
        (
            Some(WeaponClass::Thrown),
            AnimState::Thrown,
            "thrown__overhand_throw",
        ),
    ] {
        let mut animator = Animator::new(&manifest, 0.);
        animator.act_variant(state, 0., 1);
        animator.update(&manifest, &clips, &standing(None), 0.);
        // This feed event uses take one. Some moves only ship the base
        // take, others acquired a second authored clip in the new library.
        let alternate = format!("{expected}-v1");
        let expected = if db.entries().iter().any(|e| e.record().id == alternate) {
            alternate.as_str()
        } else {
            expected
        };
        assert_eq!(animator.perform(class), Some(expected));
        let entry = db
            .entries()
            .iter()
            .find(|e| e.record().id == expected)
            .unwrap();
        let clip = entry.clip(df_anim::MotionFit::WholeBody);
        let mut reference = clip.sample(entry.record().release_s.unwrap(), false);
        IkBackend::default().solver().enforce_limits(&mut reference);
        let at = release_ms_for(&manifest, &AnimProfile::default(), state, 1);
        assert!(at > CROSSFADE_MS);
        let pose = animator.pose(&clips, &reference, at);
        for bone in [StandardBone::LeftUpperArm, StandardBone::RightUpperArm] {
            let a = pose.rotation(bone);
            let b = reference.rotation(bone);
            assert!(
                (a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w).abs() > 0.9999,
                "{expected} {bone:?}"
            );
        }
    }
}
