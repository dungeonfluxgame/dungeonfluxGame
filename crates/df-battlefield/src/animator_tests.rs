use std::collections::BTreeMap;
use std::path::PathBuf;

use df_rig::{
    Conventions, Mat4, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose, Vec3,
};

use crate::animator::{
    ATTACK_EVENT, Animator, CROSSFADE_MS, DAMAGE_EVENT, FLINCH_MS, FeedAct, FigureInput, Footing,
    GET_UP_MS, HURT_WAIT_MS, LIE_MS, Pace, Role, SPELL_EVENT, STRIKE_MS, action_ms, action_ms_for,
    aim_turn, body_anchors, change_entry, feed_acts, figure_matrix, footing, ground_lift,
    load_entry, move_pace_for, moving_state, pace, release_hand, release_ms, release_ms_for,
    release_pose, release_pose_for,
};
use crate::figures::Pose;
use crate::models::{
    AnimProfile, AnimState, AnimStyle, ModelManifest, Motion, Procedural, SrdClass, SrdSpecies,
    StateEntry,
};
use crate::sprites::FEET_LIFT_M;
use crate::wire::{CoverView, CueKind, CueView, FeedLine, ShotView};

fn models_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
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
        for hip_height_m in [0.6, 0.9, 1.0] {
            let paced = pace(state, planted, hip_height_m, 1.5, &locomotion);
            assert!((450.0..=900.0).contains(&paced.step_ms));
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
    // A bought clip plays only its window, at its speed, and its blow lands at its contact
    // frame: the attack's swing from 0.35 s to 2.4 s at 1.3, landing at 1.08 s.
    let melee_ms = action_ms(&manifest, &clips, AnimState::Melee).expect("a swing");
    assert!(
        (melee_ms - (2.4 - 0.35) / 1.3 * 1000.0).abs() < 0.5,
        "{melee_ms}"
    );
    let blow = release_ms(&manifest, AnimState::Melee);
    assert!((blow - (1.08 - 0.35) / 1.3 * 1000.0).abs() < 0.5, "{blow}");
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
        let species = crate::figures::heights()
            .species_m(&entry.species, entry.size)
            .expect("the species' height");
        assert!(
            (drawn / species - 1.0).abs() < 0.05,
            "{name}: drawn {drawn} m, its species {species} m"
        );
        // A picture of a human of its size stands the same height (`sprites::add_sprite`).
        if entry.species == "human" {
            let picture = crate::figures::height_m(entry.size);
            assert!(
                (drawn / picture - 1.0).abs() < 0.05,
                "{name}: drawn {drawn} m, a picture of its size {picture} m"
            );
        }
        // In its combat stance it crouches a little under that.
        let mut animator = Animator::new(&manifest, 0.0);
        animator.update(&manifest, &clips, &standing(None), 0.0);
        let pose = animator.pose(&clips, profile.bind_pose(), 0.0);
        let mut locals = Vec::new();
        profile.pose_locals(&model.rig, &pose, &mut locals);
        model.rig.world_matrices(&locals, &mut worlds);
        model.skin.joint_matrices(&worlds, &mut joints);
        let stance = tall(&skinned(&model, &joints, &placed));
        assert!(
            (0.84..0.92).contains(&(stance / drawn)),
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

    // Every locomotion clip and species pace_scale keeps feet synced to floor speed.
    for species in SrdSpecies::ALL {
        let profile = AnimProfile {
            species_id: Some(species.key().to_owned()),
            ..AnimProfile::default()
        };
        for squares in [1, 2, 4] {
            let paced = move_pace_for(&manifest, &clips, &profile, 0.9, squares, 1.5)
                .expect("every species paces walk and run");
            assert!(
                (450.0..=900.0).contains(&paced.step_ms),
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
