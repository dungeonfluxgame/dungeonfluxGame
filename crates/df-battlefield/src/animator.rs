//! How a rigged figure moves, kept free of the page so it is tested natively
//! (planning/battle-models.md, "Drawing and driving"). The feed says what each figure does
//! ([`feed_acts`]); an [`Animator`] per figure turns that, its pose and its walk into a
//! standard-skeleton pose each frame: a base state (idle breathing, a walk or run whose clip
//! speed matches the figure's pace, lying when prone, down or dead) with actions played over it
//! (a cast, a strike), each switch inertialized over [`CROSSFADE_MS`] by `df_rig`'s motion port
//! (the outgoing pose's offset and velocity decay into the new motion, so a figure interrupted
//! mid-swing keeps its momentum), and a flinch laid on top when the hit flash shows. What each
//! state plays comes from the models manifest's table, fallbacks
//! included. Every change of state is a log line ([`change_entry`]).
//!
//! A figure given a motion machine ([`Animator::attach_engine`]) stands, walks and runs by it
//! and plays the moves the battle scripts cue ([`Animator::cue`], `crate::motion_driver`); the
//! manifest's table still keeps the figure's state and the time of each act, and plays any act
//! no cue replaced. A figure with no machine plays the table as before.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod injury;

use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

use df_rig::{
    IkBackend, IkPose, IkSolver, LegIkConfig, LegSide, Mat4, MotionBackend, MotionTransition, Quat,
    Rig, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose, Transform, Vec3,
};

use crate::figures::Pose;
use crate::models::{
    AnimProfile, AnimState, ClipEntry, Locomotion, ModelManifest, Motion, Procedural, Resolved,
};
use crate::motion::LUNGE_MS;
use crate::motion_driver::{DriverFrame, EngineCue, EngineDriver, MotionLog};
use crate::sprites::{FEET_LIFT_M, LYING_LIFT_M};
use crate::wire::{CueKind, FeedLine, VfxLogEntry, VfxPhase};

/// The rules' event names the figures act out.
pub const ATTACK_EVENT: &str = "attack_roll";
pub const SPELL_EVENT: &str = "spell_cast";
pub const DAMAGE_EVENT: &str = "damage";
/// A turn begins (the dice tray and the sound read it too).
pub const TURN_EVENT: &str = "turn_start";

/// How long one motion's switch into the next takes to settle, in milliseconds.
pub const CROSSFADE_MS: f64 = 200.0;
/// How far apart the poses an inertialized switch reads its velocities from, in milliseconds
/// (one clip frame).
const MOTION_FRAME_MS: f64 = 1000.0 / 30.0;
/// How many switches still settling are kept behind the current one (a switch mid-switch starts
/// from the pose the earlier one was blending): a bound on the work of a burst of interrupts,
/// each switch reading the one before it twice.
const FADE_DEPTH: usize = 6;
/// The span the idle phase of [`idle_phase_ms`] is spread over: longer than every idle loop.
const IDLE_PHASE_SPAN_MS: u64 = 4000;
/// How long the procedural strike lasts: the lunge it goes with.
pub const STRIKE_MS: f64 = LUNGE_MS;
/// How long the procedural flinch lasts.
pub const FLINCH_MS: f64 = 400.0;
/// How long a figure takes to collapse and lie down, or to stand up.
pub const LIE_MS: f64 = 900.0;
/// How long a figure fallen by a clip takes to get up: its fall's last pose blended into its
/// stance (no get-up clip yet).
pub const GET_UP_MS: f64 = 600.0;
/// The share of a fall spent buckling at the knees before the body tips back.
const BUCKLE_SHARE: f32 = 0.35;
/// How far the knees bend at the deepest of the buckle, and as the figure lies at rest.
const BUCKLE_KNEE_RADIANS: f32 = 1.1;
const LYING_KNEE_RADIANS: f32 = 0.35;
/// The share of the strike at which the blow lands.
const STRIKE_BLOW_SHARE: f32 = 0.6;
/// How long a `damage` line's flinch waits for the target's hit flash before it plays anyway.
pub const HURT_WAIT_MS: f64 = 1500.0;
/// The hit flash's strength that starts the flinch.
const FLASH_STARTS: f32 = 0.35;
/// How fast a figure turns toward its heading, in radians a second.
pub const TURN_RADIANS_PER_S: f32 = 9.0;
/// One breath, and how far it lifts the chest.
const BREATH_PERIOD_MS: f64 = 3600.0;
const BREATH_RADIANS: f32 = 0.021;
/// How far the arms hang down from the T-pose when standing, and how far the elbows bend.
const ARMS_DOWN_RADIANS: f32 = 1.25;
const ELBOW_RADIANS: f32 = 0.25;

/// Whom a feed act is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The combatant the line is by.
    Actor,
    /// A combatant the line is aimed at.
    Target,
}

/// One figure's part in a feed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedAct {
    pub id: String,
    pub state: AnimState,
    pub role: Role,
}

/// What `line` has its figures do. An `attack_roll`'s attacker acts it out by the cue's kind and
/// the weapon's facts (`thrown`, `heavy`), never by the roll's outcome: its swing starts before
/// the die lands, so a critical hit's own swing would give the result away (a critical shows
/// at the reveal, in the camera's slow motion). A spell's attack is acted out in its
/// `spell_cast` instead. A target it missed parries a melee blow and dodges a missile, as the
/// blow lands after the reveal. A `spell_cast`'s caster casts; a `damage` line's target is hurt.
pub fn feed_acts(line: &FeedLine) -> Vec<FeedAct> {
    let act = |id: &str, state, role| FeedAct {
        id: id.to_owned(),
        state,
        role,
    };
    let mut acts = Vec::new();
    match line.kind.as_str() {
        SPELL_EVENT => acts.extend(
            line.actor
                .as_deref()
                .map(|actor| act(actor, AnimState::Cast, Role::Actor)),
        ),
        DAMAGE_EVENT => acts.extend(
            line.target
                .as_deref()
                .map(|target| act(target, AnimState::Hurt, Role::Target)),
        ),
        ATTACK_EVENT => {
            let cue = line.cue.as_ref();
            let ranged = cue.is_some_and(|cue| cue.kind == CueKind::Ranged);
            let state = match cue {
                Some(cue) if ranged && cue.thrown => AnimState::Thrown,
                _ if ranged => AnimState::Ranged,
                Some(cue) if cue.heavy => AnimState::MeleeHeavy,
                _ => AnimState::Melee,
            };
            let by_spell = cue.is_some_and(|cue| cue.spell.is_some());
            if let Some(actor) = line.actor.as_deref().filter(|_| !by_spell) {
                acts.push(act(actor, state, Role::Actor));
            }
            let missed = if ranged {
                AnimState::Dodge
            } else {
                AnimState::Parry
            };
            for shot in line.shots.iter().filter(|shot| shot.hit == Some(false)) {
                acts.push(act(&shot.target, missed, Role::Target));
            }
        }
        _ => {}
    }
    acts
}

/// How a modelled figure walks one move: walking or running, the time it takes over a square,
/// and how fast its clip plays so its feet keep to the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// [`AnimState::Walk`] or [`AnimState::Run`].
    pub state: AnimState,
    pub step_ms: f64,
    /// The clip's playback rate (1 is as bought).
    pub rate: f32,
}

impl Pace {
    /// How long a walk of `legs` squares takes at this pace, in milliseconds.
    pub fn walk_ms(&self, legs: usize) -> f64 {
        crate::motion::travel_duration_ms(self.step_ms, legs)
    }
}

/// How a figure whose hips stand `hip_height_m` high (on the battlefield) moves `squares`
/// squares `square_m` wide: walking or running by `manifest.locomotion`, at the pace of the clip
/// that state plays; `None` when it plays no clip or the clip never plants a foot. The page
/// walks a modelled figure at it and the host holds its paced ticks for it, so both time a move
/// alike (planning/battle-models.md, "Built").
pub fn move_pace(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    hip_height_m: f32,
    squares: usize,
    square_m: f32,
) -> Option<Pace> {
    move_pace_for(
        manifest,
        clips,
        &AnimProfile::default(),
        hip_height_m,
        squares,
        square_m,
    )
}

/// [`move_pace`] resolved for `profile`, honoring per-style and per-species locomotion clips and
/// `species_locomotion.pace_scale` while keeping feet planted to the ground.
pub fn move_pace_for(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    profile: &AnimProfile,
    hip_height_m: f32,
    squares: usize,
    square_m: f32,
) -> Option<Pace> {
    let locomotion = &manifest.locomotion;
    let state = moving_state(squares, locomotion);
    let Motion::Clip(clip) = manifest.resolve_for(profile, state, 0)?.motion else {
        return None;
    };
    let planted = clips.get(&clip)?.planted_speed_hip_heights_per_s()?;
    // Both the host hold and the renderer use this distance-based target.
    // Ease from a short jog to a full run and only sprint on a long path.
    // Derive clip rate from the final clamped speed so the plant stays put.
    let stride = if state == AnimState::Run {
        let extra = squares.saturating_sub(locomotion.run_from_squares).min(4);
        0.89 + 0.23 * ease(extra as f32 / 4.0)
    } else {
        1.0
    };
    let pace_scale = manifest.pace_scale_for(profile) * stride;
    let [shortest_ms, longest_ms] = locomotion.square_ms;
    let ground_mps = f64::from(planted * hip_height_m).max(1e-3);
    let natural_ms = f64::from(square_m) / ground_mps * 1000.0;
    let step_ms = (natural_ms / f64::from(pace_scale)).clamp(shortest_ms, longest_ms);
    Some(Pace {
        state,
        step_ms,
        rate: (natural_ms / step_ms) as f32,
    })
}

/// The Meshy take is at 30 Hz. The hips pass over the shoulders at
/// sample 29. Give the inversion more screen time without changing
/// the impact beat, clip duration, or velocities at the two blend points.
const ROLL_CONTACT_S: f32 = 29. / 30.;
fn roll_time(t: f32) -> f32 {
    let delta = t - ROLL_CONTACT_S;
    t - 0.39 * delta * (1. - ease(delta.abs() / 0.43))
}

/// The source kicks one leg out straight above the head. Fold it under
/// the moving pelvis while keeping the asymmetry and side roll of the
/// imported pose. The rig's normal anatomical limits still run afterwards.
fn tuck_roll(pose: &mut StandardPose, t: f32) {
    use StandardBone::*;
    let gather = ease((t - 0.63) / 0.25) * (1. - ease((t - 1.08) / 0.23));
    for (thigh, knee, flex, draw) in [
        (LeftUpperLeg, LeftLowerLeg, 1.96, 0.16),
        (RightUpperLeg, RightLowerLeg, 1.89, 0.34),
    ] {
        let bend = pose.rotation(knee).angle_to(Quat::IDENTITY);
        let extra = (flex - bend).max(0.) * gather;
        pose.turn(knee, about(X, extra));
        pose.turn(thigh, about(X, -draw * gather));
    }
}

/// Time uncued evasions against the arrival of the missile. The imported
/// clips are at their lowest evasive poses on frames 29 and 15 at 30 Hz.
/// A late read or unfinished walk must never backdate the animation.
pub fn dodge_start_ms(
    manifest: &ModelManifest,
    profile: &AnimProfile,
    variant: u64,
    ready: f64,
    contact: f64,
) -> f64 {
    let Some(Motion::Clip(id)) = manifest
        .resolve_for(profile, AnimState::Dodge, variant)
        .map(|m| m.motion)
    else {
        return contact;
    };
    let peak = match id.as_str() {
        "roll_dodge" => ROLL_CONTACT_S,
        "stand_dodge" => 15. / 30.,
        _ => return contact,
    };
    let Some(clip) = manifest.clips.get(&id) else {
        return contact;
    };
    let windup = (peak - clip.from_s.unwrap_or(0.)).max(0.) / clip.speed;
    (contact - f64::from(windup) * 1000.).max(ready)
}

/// How long action `state` plays, in milliseconds: its clip at the clip's `speed`, or its
/// procedural motion's own length; `None` for a state that lasts until the next.
pub fn action_ms(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    state: AnimState,
) -> Option<f64> {
    action_ms_for(manifest, clips, &AnimProfile::default(), state, 0)
}

/// [`action_ms`] resolved for `profile` and deterministic `variant_index`.
pub fn action_ms_for(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    profile: &AnimProfile,
    state: AnimState,
    variant_index: u64,
) -> Option<f64> {
    let motion = manifest.resolve_for(profile, state, variant_index)?.motion;
    motion_ms(manifest, &motion, clips)
}

/// When action `state`'s effect leaves the figure, in milliseconds from the action's start: its
/// clip's `release_s` at the clip's `speed`, or the procedural strike's blow; 0 for an action
/// without one.
pub fn release_ms(manifest: &ModelManifest, state: AnimState) -> f64 {
    release_ms_for(manifest, &AnimProfile::default(), state, 0)
}

/// [`release_ms`] resolved for `profile` and deterministic `variant_index`.
pub fn release_ms_for(
    manifest: &ModelManifest,
    profile: &AnimProfile,
    state: AnimState,
    variant_index: u64,
) -> f64 {
    match manifest
        .resolve_for(profile, state, variant_index)
        .map(|resolved| resolved.motion)
    {
        Some(Motion::Clip(clip)) => manifest
            .clips
            .get(&clip)
            .and_then(|entry| {
                let from_s = entry.from_s.unwrap_or(0.0);
                Some(f64::from((entry.release_s? - from_s) / entry.speed) * 1000.0)
            })
            .unwrap_or(0.0),
        Some(Motion::Procedural(Procedural::Strike)) => STRIKE_MS * f64::from(STRIKE_BLOW_SHARE),
        _ => 0.0,
    }
}

/// How far a figure acting `state` turns from what it aims at, in radians added to its heading:
/// its clip's `turn_deg` (an archer stands side-on), 0 otherwise.
pub fn aim_turn(manifest: &ModelManifest, state: AnimState) -> f32 {
    aim_turn_for(manifest, &AnimProfile::default(), state, 0)
}

/// [`aim_turn`] resolved for `profile` and deterministic `variant_index`.
pub fn aim_turn_for(
    manifest: &ModelManifest,
    profile: &AnimProfile,
    state: AnimState,
    variant_index: u64,
) -> f32 {
    match manifest
        .resolve_for(profile, state, variant_index)
        .map(|resolved| resolved.motion)
    {
        Some(Motion::Clip(clip)) => manifest
            .clips
            .get(&clip)
            .map_or(0.0, |entry| entry.turn_deg.to_radians()),
        _ => 0.0,
    }
}

/// How fast `motion` plays as an action: its clip's `speed`, 1 for a procedural motion.
fn action_rate(manifest: &ModelManifest, motion: &Motion) -> f32 {
    match motion {
        Motion::Clip(clip) => manifest.clips.get(clip).map_or(1.0, |entry| entry.speed),
        Motion::Procedural(_) => 1.0,
    }
}

/// Whether a move of `squares` squares walks or runs.
pub fn moving_state(squares: usize, locomotion: &Locomotion) -> AnimState {
    if squares >= locomotion.run_from_squares {
        AnimState::Run
    } else {
        AnimState::Walk
    }
}

/// The pace of a figure whose hips stand `hip_height_m` high (on the battlefield) moving in
/// `state` over squares `square_m` wide with a clip whose planted foot moves at
/// `planted_hip_heights_per_s`: its natural time over a square, held to `locomotion.square_ms`,
/// and the rate that makes the clip's ground speed the figure's.
pub fn pace(
    state: AnimState,
    planted_hip_heights_per_s: f32,
    hip_height_m: f32,
    square_m: f32,
    locomotion: &Locomotion,
) -> Pace {
    let [shortest_ms, longest_ms] = locomotion.square_ms;
    let ground_mps = f64::from(planted_hip_heights_per_s * hip_height_m).max(1e-3);
    let natural_ms = f64::from(square_m) / ground_mps * 1000.0;
    let step_ms = natural_ms.clamp(shortest_ms, longest_ms);
    Pace {
        state,
        step_ms,
        rate: (natural_ms / step_ms) as f32,
    }
}

/// What the page tells a figure's animator each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FigureInput {
    pub pose: Pose,
    /// Its walk's pace while it walks.
    pub moving: Option<Pace>,
    /// Its hit flash now, 0 to 1.
    pub flash: f32,
    /// The heading it should face (radians about the vertical, 0 toward +Z).
    pub heading: f32,
}

/// A change of state, for the log.
#[derive(Debug, Clone, PartialEq)]
pub struct StateChange {
    pub from: AnimState,
    pub to: AnimState,
    pub resolved: Resolved,
    pub at_ms: f64,
    /// How long it plays; 0 for a state that lasts until the next.
    pub duration_ms: f64,
}

#[derive(Debug, Clone, Copy)]
struct ActionSpec {
    state: AnimState,
    at_ms: f64,
    variant: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct Playing {
    variant: u64,
    performance: Option<crate::performance::Performance>,
    state: AnimState,
    motion: Motion,
    started_ms: f64,
    rate: f32,
    /// When an action ends; `None` for a base state, which loops (or holds its last frame).
    until_ms: Option<f64>,
    /// The manifest's entry of the clip it plays: its window and whether it holds.
    clip: Option<ClipEntry>,
}

/// The manifest's entry of the clip `motion` plays, when it plays one.
fn clip_entry(manifest: &ModelManifest, motion: &Motion) -> Option<ClipEntry> {
    match motion {
        Motion::Clip(id) => manifest.clips.get(id).cloned(),
        Motion::Procedural(_) => None,
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Clone, Default, PartialEq)]
struct CarryState {
    mix: f32,
    lift: f32,
    at_ms: Option<f64>,
    rest_weight: f32,
    rest_ms: Option<f64>,
}

/// One figure's animation (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct Animator {
    profile: AnimProfile,
    /// Per-state action counter cycling variant clip pools when no explicit `seq` is given.
    variant_counts: BTreeMap<AnimState, u64>,
    playing: Playing,
    /// The switch still settling into `playing`, when one is.
    fading: Option<Box<Fade>>,
    /// Actions and timed reactions to start, each with `(state, at_ms, variant_index)`.
    queued: Vec<(AnimState, f64, u64)>,
    /// When the flinch began.
    flinch_ms: Option<f64>,
    /// A hurt waiting for its hit flash, its variant index, and when it plays without one.
    hurt_by_ms: Option<(f64, u64)>,
    flash: f32,
    impact_ms: Option<f64>,
    guard_before_hit: Option<StandardPose>,
    lie_share: f32,
    heading: Option<f32>,
    gaze: [f32; 3],
    guard_class: Option<df_rig::WeaponClass>,
    shield_share: f32,
    close_guard: f32,
    low_guard: f32,
    #[cfg(any(target_arch = "wasm32", test))]
    carry: CarryState,
    gaze_at_ms: Option<f64>,
    relaxed_since: Option<f64>,
    portrait_start: Option<(bool, f64)>,
    last_ms: Option<f64>,
    /// The IK library behind `df_rig`'s port whose joint guard keeps every pose human.
    ik_backend: IkBackend,
    /// The motion library behind `df_rig`'s port that blends each switch.
    motion_backend: MotionBackend,
    /// The motion machine that drives the figure, once it has one.
    engine: Option<EngineDriver>,
    /// When the act a cued move replaced started: the table keeps its state and time while
    /// the machine shows the move.
    cued_ms: Option<f64>,
    /// The cued moves started and ended since the log was last taken.
    motion_log: Vec<MotionLog>,
    /// Blend weight (0..=1) for layering an upper-body attack/parry over live locomotion.
    upper_layer_weight: f32,
    /// Whether the figure is currently holding a crouch stance.
    crouching: bool,
    /// Smoothly blended crouch weight (0..=1) applied before joint limits and foot IK.
    crouch_weight: f32,
    /// Stage time at which the most recent finite action (`until_ms`) ended, used to keep
    /// post-strike recovery unthrottled in crowd battles.
    last_action_end_ms: Option<f64>,
}

/// A switch from one motion to the one after it: what played, when it switched, and the switch
/// that motion was itself still settling from (so an interrupt starts from the pose on screen).
#[derive(Debug, Clone, PartialEq)]
struct Fade {
    from: Playing,
    since_ms: f64,
    prior: Option<Box<Fade>>,
}

/// Whether `state` can layer onto the upper body while lower-body locomotion keeps striding.
fn is_upper_body_action(state: AnimState) -> bool {
    matches!(
        state,
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical | AnimState::Parry
    )
}

/// Composites `upper`'s torso, head, and arms onto `base` while preserving `base`'s hips and
/// lower-body stride so foot-placement IK remains grounded with zero sliding.
fn blend_upper_body(base: &mut StandardPose, upper: &StandardPose, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let spine_w = w * 0.65;
    base.set_rotation(
        StandardBone::Spine,
        base.rotation(StandardBone::Spine)
            .slerp(upper.rotation(StandardBone::Spine), spine_w),
    );
    for bone in [
        StandardBone::Chest,
        StandardBone::UpperChest,
        StandardBone::Neck,
        StandardBone::Head,
        StandardBone::LeftShoulder,
        StandardBone::LeftUpperArm,
        StandardBone::LeftLowerArm,
        StandardBone::LeftHand,
        StandardBone::RightShoulder,
        StandardBone::RightUpperArm,
        StandardBone::RightLowerArm,
        StandardBone::RightHand,
    ] {
        base.set_rotation(bone, base.rotation(bone).slerp(upper.rotation(bone), w));
    }
}

/// Lowers the pelvis and adds anatomical hip/knee/ankle/torso flexion so crouching blends
/// cleanly with idle, walking, attacking, and shielding while keeping boots grounded for IK.
fn apply_crouch(pose: &mut StandardPose, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let knee = 0.92 * w;
    let hip = knee * 0.56;
    for (thigh, shin, foot) in [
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
        pose.turn(thigh, about(X, -hip));
        pose.turn(shin, about(X, knee));
        pose.turn(foot, about(X, -(knee - hip)));
    }
    let reach = 0.5 * hip.cos() + 0.5 * (knee - hip).cos();
    let mut travel = pose.hips_travel();
    travel.y -= 1.0 - reach;
    pose.set_hips_travel(travel);
    pose.turn(StandardBone::Spine, about(X, 0.22 * w));
    pose.turn(StandardBone::Chest, about(X, 0.14 * w));
    pose.turn(StandardBone::Neck, about(X, -0.24 * w));
    pose.turn(StandardBone::Head, about(X, -0.10 * w));
}

/// The switches of `fade`'s chain a switch reading it from `read_ms` on still sees: each kept
/// while it is still settling when the switch after it reads it (a frame before that switch),
/// at most [`FADE_DEPTH`] deep.
fn still_settling(fade: Option<Box<Fade>>, read_ms: f64, depth: usize) -> Option<Box<Fade>> {
    let mut fade =
        fade.filter(|fade| depth <= FADE_DEPTH && read_ms < fade.since_ms + fade.length_ms())?;
    fade.prior = still_settling(
        fade.prior.take(),
        fade.since_ms - MOTION_FRAME_MS,
        depth + 1,
    );
    Some(fade)
}

impl Fade {
    /// Getting up from a held fall is an eased blend of its own, [`GET_UP_MS`] long.
    fn gets_up(&self) -> bool {
        self.from.clip.as_ref().is_some_and(|clip| clip.hold)
    }

    fn length_ms(&self) -> f64 {
        if self.gets_up() {
            GET_UP_MS
        } else {
            CROSSFADE_MS
        }
    }
}

/// A deterministic idle phase for the figure `id`, in milliseconds (0 to 4 s): added to an idle
/// figure's breath clock so two figures on the same idle clip do not breathe in lockstep.
#[must_use]
pub fn idle_phase_ms(id: &str) -> f64 {
    // FNV-1a: stable across runs, platforms and builds (no random seed).
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash % IDLE_PHASE_SPAN_MS) as f64
}

impl Animator {
    /// A figure standing idle from `now_ms` with the default animation profile.
    pub fn new(manifest: &ModelManifest, now_ms: f64) -> Self {
        Self::with_profile(manifest, AnimProfile::default(), now_ms)
    }

    /// A figure standing idle from `now_ms` driven by `profile`.
    pub fn with_profile(manifest: &ModelManifest, profile: AnimProfile, now_ms: f64) -> Self {
        let motion = manifest
            .resolve_for(&profile, AnimState::Idle, 0)
            .map_or(Motion::Procedural(Procedural::Breathe), |resolved| {
                resolved.motion
            });
        Self {
            profile,
            variant_counts: BTreeMap::new(),
            playing: Playing {
                variant: 0,
                performance: None,
                state: AnimState::Idle,
                clip: clip_entry(manifest, &motion),
                motion,
                started_ms: now_ms,
                rate: 1.0,
                until_ms: None,
            },
            fading: None,
            queued: Vec::new(),
            flinch_ms: None,
            hurt_by_ms: None,
            flash: 0.0,
            impact_ms: None,
            guard_before_hit: None,
            lie_share: 0.0,
            heading: None,
            gaze: [0.; 3],
            guard_class: None,
            shield_share: 0.,
            close_guard: 0.,
            low_guard: 0.,
            #[cfg(any(target_arch = "wasm32", test))]
            carry: CarryState::default(),
            gaze_at_ms: None,
            relaxed_since: None,
            portrait_start: None,
            last_ms: None,
            ik_backend: IkBackend::default(),
            motion_backend: MotionBackend::default(),
            engine: None,
            cued_ms: None,
            motion_log: Vec::new(),
            upper_layer_weight: 0.0,
            crouching: false,
            crouch_weight: 0.0,
            last_action_end_ms: None,
        }
    }

    /// Hands the figure the motion machine that drives it from now, built for weapon class
    /// `weapon` (`MotionLibrary::machine`), on a battlefield whose squares are `square_m` wide.
    /// The hand-over from the manifest's clips is eased. A machine already there gives way to
    /// this one (the weapon in hand changed): the cues waiting on it stay, and the figure
    /// eases from the old stance into the new one. Change it only while
    /// [`Animator::engine_mid_move`] is false: a playing move would be cut.
    pub fn attach_engine(
        &mut self,
        machine: df_anim::MotionMachine,
        weapon: Option<df_rig::WeaponClass>,
        square_m: f32,
    ) {
        match &mut self.engine {
            Some(engine) => engine.rearm(machine, weapon),
            None => self.engine = Some(EngineDriver::new(machine, weapon, square_m)),
        }
    }

    /// Resolve newly streamed grips during a paused load. Keep the clocks
    /// for actions, travel, weapon changes and reactions frozen.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn settle_loaded_guard(&mut self) {
        if self.state() == AnimState::Idle
            && let Some(driver) = &mut self.engine
            && !driver.busy()
        {
            driver.settle_initial_guard();
            self.carry.rest_ms = None;
            self.carry.at_ms = None;
            self.gaze_at_ms = None;
        }
    }

    /// Whether a cued move plays on the machine now, or follows the one playing.
    pub fn engine_mid_move(&self) -> bool {
        self.engine.as_ref().is_some_and(EngineDriver::mid_move)
    }

    /// The weapon class the figure's machine was built for; `None` without a machine.
    pub fn engine_weapon(&self) -> Option<Option<df_rig::WeaponClass>> {
        self.engine.as_ref().map(EngineDriver::weapon)
    }

    /// Whether a cued move plays on the machine or waits for its moment.
    pub fn engine_busy(&self) -> bool {
        self.engine.as_ref().is_some_and(EngineDriver::busy)
    }

    /// How much of the figure's pose is the machine's now: 0 the manifest's clips (and always
    /// without a machine), 1 the machine.
    pub fn engine_share(&self) -> f32 {
        self.engine.as_ref().map_or(0.0, EngineDriver::share)
    }

    /// Whether the machine has any of the figure's pose now, so its arms and weapons are the
    /// rig library's hold's (`crate::weapon_hold`): the page's older arm corrections and
    /// socket placement, tuned on the manifest's clips, are then not run. Always false
    /// without a machine, and while the manifest's clips alone pose the figure.
    pub fn arms_by_hold(&self) -> bool {
        self.engine_share() > 0.0
    }

    /// The ground speed the machine's gait is at, in metres a second; 0 without a machine.
    pub fn engine_speed_m_s(&self) -> f32 {
        self.engine.as_ref().map_or(0.0, EngineDriver::speed_m_s)
    }

    /// The host can return to idle before a motion finishes. Keep the
    /// original arm timing through locomotion, handover and recovery.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn resting_grip(&self, now_ms: f64) -> bool {
        self.engine_share() >= 0.999
            && self.cued_move().is_none()
            && self.engine_speed_m_s() < 0.01
            && self.state() == AnimState::Idle
            && !self.is_acting(now_ms)
    }

    /// The key of the cued move the machine plays now.
    pub fn cued_move(&self) -> Option<&str> {
        self.engine.as_ref().and_then(EngineDriver::playing)
    }

    /// Lift and nock while the recorded bow move is waiting to begin.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn waiting_draw(
        &self,
        manifest: &ModelManifest,
        now_ms: f64,
    ) -> Option<(u64, f32, bool)> {
        if self.state() != AnimState::Idle {
            return None;
        }
        let (seq, start) = self.engine.as_ref()?.waiting_draw(now_ms)?;
        let duration = release_ms_for(manifest, &self.profile, AnimState::Ranged, seq).max(1.);
        let t = ((now_ms - start) / duration) as f32;
        Some((seq, ease(t / 0.68), (0.1..1.).contains(&t)))
    }

    /// The imported 49-frame Meshy roll is distinct from the excluded
    /// database crouch with the same name. Only the playing clip owns this
    /// tumble. A defence cue can use that clip as a dormant fallback.
    pub fn rolling(&self) -> bool {
        self.state() == AnimState::Dodge
            && self.cued_ms != Some(self.playing.started_ms)
            && matches!(&self.playing.motion, Motion::Clip(id) if id == "roll_dodge")
    }

    /// The imported take was stripped of horizontal root motion. Gather
    /// behind the mark, turn over the shoulder and step back into guard,
    /// returning exactly to the combatant's square before the idle blend.
    pub fn roll_offset(&self, now_ms: f64, height: f32, square: f32) -> f32 {
        if !self.rolling() {
            return 0.;
        }
        let t = self.action_clip_time_s(now_ms).unwrap_or(0.);
        let forward = -ease(t / 0.63) + 2. * ease((t - 0.63) / 0.60) - ease((t - 1.23) / 0.37);
        forward * (0.235 * height).min(0.30 * square)
    }

    /// Neither a cued airborne move nor a clip roll can plant standing legs.
    pub fn off_feet(&self) -> bool {
        self.rolling()
            || self
                .engine
                .as_ref()
                .is_some_and(|engine| engine.share() > 0.0 && engine.off_feet())
    }

    /// The figure plays cued move `cue` on its machine from `cue.at_ms`, in place of the act it
    /// replaces. Without a machine the figure acts as before ([`Animator::cue_clips`]).
    pub fn cue(&mut self, cue: EngineCue) {
        match &mut self.engine {
            Some(engine) => engine.cue(cue),
            None => {
                let log =
                    MotionLog::clips(cue.id, &cue.key, cue.variation, cue.act_at_ms, "no_machine");
                self.cue_clips(log, cue.fallback);
            }
        }
    }

    /// A cued move the machine cannot play (`log` says which and why): the figure acts
    /// `fallback`, the act the cue replaced, at `log.at_ms`, exactly as with no cue.
    pub fn cue_clips(&mut self, log: MotionLog, fallback: Option<(AnimState, u64)>) {
        if let Some((state, variant)) = fallback {
            self.act_variant(state, log.at_ms, variant);
        }
        self.motion_log.push(log);
    }

    /// Ends the looping move the machine plays, at `at_ms` (stop cue `cue`).
    pub fn stop_cue(&mut self, cue: u64, at_ms: f64) {
        if let Some(engine) = &mut self.engine {
            engine.stop(cue, at_ms);
        }
    }

    /// The cued moves started and ended since the last call, for the log
    /// (`motion_driver::motion_entry`).
    pub fn take_motion_log(&mut self) -> Vec<MotionLog> {
        std::mem::take(&mut self.motion_log)
    }

    /// Updates this figure's animation profile; takes effect on the next state transition or
    /// immediately when the figure is currently idle on a different clip.
    pub fn set_profile(&mut self, manifest: &ModelManifest, profile: AnimProfile, now_ms: f64) {
        if self.profile == profile {
            return;
        }
        self.profile = profile;
        if self.playing.state == AnimState::Idle
            && self.playing.until_ms.is_none()
            && let Some(resolved) = manifest.resolve_for(&self.profile, AnimState::Idle, 0)
            && resolved.motion != self.playing.motion
        {
            let next = Playing {
                variant: 0,
                performance: None,
                state: AnimState::Idle,
                clip: clip_entry(manifest, &resolved.motion),
                motion: resolved.motion,
                started_ms: now_ms,
                rate: 1.0,
                until_ms: None,
            };
            self.switch_to(next, now_ms);
        }
    }

    /// The figure's current animation profile.
    pub fn profile(&self) -> &AnimProfile {
        &self.profile
    }

    /// The figure acts `state` at `at_ms` (a feed act), cycling variant pools deterministically.
    /// A hurt waits for the figure's hit flash, at most [`HURT_WAIT_MS`].
    pub fn act(&mut self, state: AnimState, at_ms: f64) {
        let count = self.variant_counts.entry(state).or_insert(0);
        let variant = *count;
        *count = count.wrapping_add(1);
        self.act_variant(state, at_ms, variant);
    }

    /// Like [`Self::act`], selecting the variant clip deterministically from `variant_index`
    /// (typically the feed line's `seq`) so browser and host stay in lockstep.
    pub fn act_variant(&mut self, state: AnimState, at_ms: f64, variant_index: u64) {
        if state == AnimState::Hurt {
            let by_ms = at_ms + HURT_WAIT_MS;
            self.hurt_by_ms = Some(match self.hurt_by_ms {
                Some((shown, existing_variant)) if shown <= by_ms => (shown, existing_variant),
                _ => (by_ms, variant_index),
            });
        } else {
            self.queued.push((state, at_ms, variant_index));
        }
    }

    /// The state playing now.
    pub fn state(&self) -> AnimState {
        self.playing.state
    }

    /// Bind the performance to the same resolved equipment as the GPU attachments. Freeze
    /// that choice through release (an airborne prop no longer occupies a socket).
    pub fn perform(&mut self, class: Option<df_rig::WeaponClass>) -> Option<&str> {
        if self.playing.state == AnimState::Idle && self.guard_class != class {
            self.guard_class = class;
            if self.playing.performance.is_some() {
                // Feed timing often changes the equipment while the actor is
                // waiting for the die, before the finite action even starts.
                let mut next = self.playing.clone();
                next.performance = None;
                self.switch_to(next, self.last_ms.unwrap_or(self.playing.started_ms));
            }
        }
        let playing = &mut self.playing;
        if playing.performance.is_none() {
            let impact = playing.clip.as_ref().and_then(|clip| {
                Some((clip.release_s? - clip.from_s.unwrap_or(0.0)) / playing.rate)
            });
            let duration = playing
                .until_ms
                .map(|until| ((until - playing.started_ms) / 1000.0) as f32);
            playing.performance = crate::performance::Performance::for_action(
                class,
                playing.state,
                playing.variant,
                duration,
                impact,
            );
        }
        Some(playing.performance.as_ref()?.id())
    }

    /// Idle look changes cannot pre-empt a cue, a fall or its recovery.
    pub fn watching(&self) -> bool {
        self.state() == AnimState::Idle
            && self.queued.is_empty()
            && !self.engine_busy()
            && !self.off_feet()
            && self.lie_share == 0.
    }

    /// Aim the chest and head independently of the feet. Keep the authored action's
    /// spine twist while reaching, then resume the idle look. Settle into quiet
    /// breathing when the party has won or withdrawn.
    pub fn track(
        &mut self,
        pose: &mut StandardPose,
        bind: &StandardPose,
        offset: Option<[f32; 3]>,
        peaceful: bool,
        now_ms: f64,
    ) {
        let dt = self
            .gaze_at_ms
            .replace(now_ms)
            .map_or(0.1, |last| ((now_ms - last) * 0.001).max(0.) as f32);
        // A scripted victory is a full-body move while the rules are idle.
        if peaceful && self.playing.state == AnimState::Idle && self.cued_move().is_none() {
            let since = *self.relaxed_since.get_or_insert(now_ms);
            *pose = pose.blend(
                &breathe(bind, now_ms),
                ease(((now_ms - since) / 550.) as f32),
            );
        } else {
            self.relaxed_since = None;
        }
        // Keep a long idle from holding a locked elbow and a cocked
        // wrist at full extension. Let the incoming take own its action.
        if !peaceful
            && self.playing.state == AnimState::Idle
            && self.cued_move().is_none()
            && self.guard_class == Some(df_rig::WeaponClass::OneHandedBlade)
        {
            let guard = ease(((now_ms - self.playing.started_ms) as f32) / 290.);
            let breath = (now_ms * 0.0031).sin() as f32;
            gesture_arm(
                pose,
                false,
                [1.12, 0.30, 0.32, 0.94 + 0.07 * breath],
                guard * 0.48,
            );
            if self.shield_share < 0.01 {
                gesture_arm(pose, true, [1.27, 0.04, 0.29, 0.77], guard * 0.41);
            }
        }
        // The physical hit precedes the damage die. A fatal cue can spend
        // that interval waiting for a floor pose, with no Hurt act at all.
        // Give it a reaction now, and keep a defender's arms close to the
        // existing guard instead of turning a stagger into an answering swing.
        let immobilized = self
            .cued_move()
            .is_some_and(|key| matches!(key, "restrained" | "stunned"));
        if immobilized {
            return;
        }
        let reacting = self
            .cued_move()
            .is_some_and(|key| key.starts_with("stagger") || key.starts_with("flinch"));
        // The reaction clip can lead the flash during hit-stop. Its clock
        // must not restart on the flash, or the legs jump up at contact.
        let age = if reacting && let Some(engine) = &self.engine {
            engine.move_elapsed_s(now_ms) * 1000.
        } else if self.playing.state == AnimState::Hurt {
            (now_ms - self.playing.started_ms) as f32
        } else {
            self.impact_ms
                .map_or(f32::INFINITY, |at| (now_ms - at) as f32)
        };
        if !peaceful
            && (reacting || age < 1300.)
            && matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
        {
            brace_for_hit(
                pose,
                self.guard_before_hit.as_ref(),
                age,
                reacting || self.playing.state == AnimState::Hurt,
            );
        } else if !peaceful && self.playing.state == AnimState::Idle && self.cued_move().is_none() {
            self.guard_before_hit = Some(pose.clone());
        }
        // Ease through the damage-roll pause. The short contact is followed by
        // a slower contraction and release. This is identical for lethal and
        // nonlethal blows until the roll has been revealed.
        if !peaceful
            && self.engine.is_some()
            && let Some(at) = self.impact_ms
            && matches!(self.playing.state, AnimState::Hurt | AnimState::Idle)
            && (self.cued_move().is_none() || reacting)
        {
            let age = (now_ms - at) as f32;
            if reacting {
                // The clip may start before the flash. Keep its footwork
                // continuous but accent the exact contact on the upper body.
                // The stop can hold age zero for two TV frames. Take
                // the initial impulse at contact, then blend into the
                // authored recoil without moving its root or feet.
                if age >= 0. {
                    let accent = 0.36 - 0.10 * ease(age / 72.);
                    flinch(pose, accent * (1. - ease((age - 62.) / 235.)));
                }
            }
            settle_hit(pose, age);
        }
        // The engine has its own recoil below. Adding the fallback bend
        // as well throws the chest clear of the incoming hand too early.
        if self.playing.state == AnimState::Hurt && !reacting {
            // Preserve the imported flinch while giving small rigs a readable
            // recoil at battle-camera scale. Feet and the walk path stay fixed.
            let t = ((now_ms - self.playing.started_ms) * 0.001) as f32;
            let impulse = ease((t + 0.022) / 0.098) * (1. - ease((t - 0.14) / 0.47));
            // Shift the pelvis back over bent knees. The equal and opposite ankle
            // rotation keeps the soles level and the shins under the moving hips.
            let bend = 0.25 * impulse;
            let mut travel = pose.hips_travel();
            travel.z -= 0.5 * bend.sin();
            travel.y -= 0.5 * (1. - bend.cos());
            pose.set_hips_travel(travel);
            for (thigh, ankle) in [
                (StandardBone::LeftUpperLeg, StandardBone::LeftFoot),
                (StandardBone::RightUpperLeg, StandardBone::RightFoot),
            ] {
                pose.turn(thigh, about(X, -bend));
                pose.turn(ankle, about(X, bend));
            }
            pose.turn(StandardBone::Spine, about(X, -0.145 * impulse));
            pose.turn(StandardBone::Chest, about(X, -0.155 * impulse));
            pose.turn(StandardBone::Head, about(X, -0.064 * impulse));
        }
        let mut desired = [0.; 3];
        let striking = matches!(
            self.playing.state,
            AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical
        );
        if (!peaceful || self.relaxed_since.is_some())
            && let Some([x, y, z]) = offset
            && x.hypot(z) > 0.001
            && (striking
                || reacting
                || matches!(
                    self.playing.state,
                    AnimState::Idle
                        | AnimState::Walk
                        | AnimState::Run
                        | AnimState::Ranged
                        | AnimState::Cast
                ))
        {
            let facing = body_turn(pose, StandardBone::Head).rotate(Z);
            let chest = body_turn(pose, StandardBone::UpperChest).rotate(Z);
            let bearing = x.atan2(z) - self.heading.unwrap_or_default();
            // Some guards counter-rotate the head against a side-on chest.
            // Steering both from the head alone leaves the torso facing away.
            // Keep the side-on stance while the head stays on the moving
            // target during draw, release and follow-through.
            // Preserve the take's shoulder turn. Let the neck compensate
            // for the torso during the swing to keep the eyes on the other actor.
            let chest_limit = if striking {
                0.12
            } else if peaceful {
                0.36
            } else if self.playing.state == AnimState::Ranged {
                0.48
            } else {
                0.78
            };
            let torso = crate::follow::wrapped(bearing - chest.x.atan2(chest.z))
                .clamp(-chest_limit, chest_limit);
            let gaze = crate::follow::wrapped(bearing - facing.x.atan2(facing.z) - torso);
            desired = [
                torso,
                gaze.clamp(-0.85, 0.85),
                (facing.y.atan2(facing.x.hypot(facing.z)) - y.atan2(x.hypot(z))).clamp(-0.54, 0.65),
            ];
        }
        if let Some(since) = self.relaxed_since {
            let elapsed = (now_ms - since) as f32;
            let glance = ease((elapsed - 180.) / 740.) * (1. - ease((elapsed - 2800.) / 980.));
            desired = desired.map(|angle| angle * glance);
        }
        for (value, goal) in self.gaze.iter_mut().zip(desired) {
            *value += (goal - *value) * (1. - (-14. * dt).exp());
        }
        let hafted = self.engine_weapon() == Some(Some(df_rig::WeaponClass::TwoHandedHafted));
        // A low hit under a broad guard turns the defender off axis.
        // Keep explicit left/right takes authoritative. Alternate the
        // shoulder on repeated front reactions using the damage variant.
        let low_hit = reacting
            && hafted
            && self.playing.state == AnimState::Hurt
            && self.cued_move().is_some_and(|key| key.ends_with("_front"))
            && offset.is_some_and(|[_, y, _]| y < -0.58);
        let roll_away = low_hit && !self.playing.variant.is_multiple_of(2);
        let guarding = !peaceful
            && (hafted || self.engine_weapon() == Some(Some(df_rig::WeaponClass::TwoHandedBlade)))
            && matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
            && (self.cued_move().is_none() || reacting);
        let near = offset.filter(|_| guarding).map_or(0., |[x, _, z]| {
            // A broad two-handed guard needs to clear the approach lane
            // before a shorter opponent steps inside the head of the club.
            if low_hit {
                // The incoming step leaves range again before the
                // flinch completes. Carry the guard through the recoil.
                let hold = ease(age / 115.) * (1. - ease((age - 330.) / 400.));
                ease((3.8 - x.hypot(z)) / 1.35).max(hold)
            } else if hafted {
                ease((2.2 - x.hypot(z)) / 0.85)
            } else {
                ease((2.5 - x.hypot(z)) / 0.86)
            }
        });
        self.close_guard += (near - self.close_guard) * (1. - (-16. * dt).exp());
        // A short entrant can walk under the forward grip. Use the
        // sightline slope, independent of each rig's height, to keep the
        // guard outboard. Level opponents still need full rib clearance.
        let low = offset.map_or(0., |[x, y, z]| {
            ease((-y / x.hypot(z).max(0.01) - 0.10) / 0.25)
        });
        self.low_guard += (low - self.low_guard) * (1. - (-18. * dt).exp());
        if self.close_guard > 0.002 && !self.off_feet() {
            // Keep the point on the outside of the opponent as they close.
            // Ease both arms back into the authored take before contact.
            // A large prop carries its weight down while the chest
            // recoils. Ease both arms together through the reaction.
            let give = if reacting {
                ease(age / 87.) * (1. - ease((age - 149.) / 295.))
            } else {
                0.
            };
            let drop = if roll_away {
                0.72
            } else if hafted {
                0.46
            } else {
                0.13
            };
            let lower = about(X, (0.27 + drop * give) * self.close_guard);
            let bearing = if low_hit {
                -0.96 + 0.42 * give
            } else if hafted {
                -0.38
            } else {
                -0.92
            };
            let outside = about(Y, bearing * self.close_guard);
            for (joint, parent) in [
                (StandardBone::LeftUpperArm, StandardBone::LeftShoulder),
                (StandardBone::RightUpperArm, StandardBone::RightShoulder),
            ] {
                let p = body_turn(pose, parent);
                pose.set_rotation(
                    joint,
                    (p.inverse() * outside * lower * p * pose.rotation(joint)).normalized(),
                );
            }
        }
        let [torso, gaze, pitch] = self.gaze;
        // Share steep sightlines with the neck. A deeper torso tilt pulls
        // the supporting shoulder out of reach during two-handed recovery.
        let trunk_pitch = pitch.clamp(-0.42, 0.48);
        let head_pitch = pitch + (pitch - trunk_pitch) * (0.30 / 0.70);
        for (bone, yaw, weight) in [
            (StandardBone::Spine, torso * 0.34, 0.10),
            (StandardBone::Chest, torso * 0.34, 0.10),
            (StandardBone::UpperChest, torso * 0.32, 0.10),
            (StandardBone::Neck, gaze * 0.52, 0.36),
            (StandardBone::Head, gaze * 0.48, 0.34),
        ] {
            let tilt = if matches!(bone, StandardBone::Neck | StandardBone::Head) {
                head_pitch
            } else {
                trunk_pitch
            };
            pose.turn(bone, about(Y, yaw) * about(X, tilt * weight));
        }
        // Keep the authored reaction's foot support. Transfer the impulse
        // through the ribs after gaze steering so looking at the attacker
        // cannot cancel the recoil or the delayed shoulder drop.
        if reacting && !peaceful && matches!(self.playing.state, AnimState::Hurt | AnimState::Idle)
        {
            let side = if roll_away || self.cued_move().is_some_and(|m| m.ends_with("_left")) {
                -1.
            } else {
                1.
            };
            let hit = if low_hit {
                // A very tall opponent needs to give ground visibly
                // while the smaller fighter is still in the close-up.
                ease(age / 85.) * (1. - ease((age - 186.) / 230.))
            } else {
                ease((age - 28.) / 110.) * (1. - ease((age - 128.) / 220.))
            };
            let fold = ease((age - 130.) / 330.) * (1. - ease((age - 535.) / 640.));
            let breath = ease((age - 265.) / 215.) * (1. - ease((age - 590.) / 720.));
            pose.turn(
                StandardBone::Spine,
                about(X, -0.34 * hit + 0.18 * fold) * about(Z, side * 0.10 * fold),
            );
            pose.turn(
                StandardBone::Chest,
                about(X, -0.21 * hit + 0.13 * fold) * about(Y, side * 0.19 * hit),
            );
            pose.turn(StandardBone::Neck, about(X, 0.10 * hit + 0.13 * breath));
            pose.turn(StandardBone::Head, about(X, -0.19 * fold));
            if low_hit {
                let roll = ease(age / 155.) * (1. - ease((age - 310.) / 440.));
                pose.turn(
                    StandardBone::Chest,
                    about(Z, side * 0.20 * roll) * about(Y, side * 0.18 * hit),
                );
                pose.turn(
                    StandardBone::Neck,
                    about(X, 0.16 * roll) * about(Y, -side * 0.13 * roll),
                );
            }
        }
        // The contact layer can add flexion to an already bent elbow.
        self.ik_backend.solver().enforce_limits(pose);
    }

    /// Enter on a live pose, then carry the gesture into a moving hold.
    /// Hidden characters wait for their own card. A late asset load must
    /// not pick up the end of somebody else's entrance.
    pub fn portrait(
        &mut self,
        pose: &mut StandardPose,
        id: &str,
        introducing: bool,
        peaceful: bool,
        visible: bool,
        now_ms: f64,
    ) {
        if !peaceful || !visible || self.playing.state != AnimState::Idle {
            self.portrait_start = None;
            return;
        }
        let (opening, start) = self.portrait_start.get_or_insert((introducing, now_ms));
        if *opening != introducing {
            *opening = introducing;
            *start = now_ms;
        }
        let time = ((now_ms - *start) / 1000.).max(0.) as f32;
        portrait_gesture(pose, id, introducing, time);
        self.ik_backend.solver().enforce_limits(pose);
    }

    /// A sword-and-shield guard keeps the main weapon's authored stance
    /// and uses the shield stance just for the arm wearing the strap.
    pub fn shield_guard(&mut self, pose: &mut StandardPose, strapped: bool, now_ms: f64) {
        let ready = strapped
            && matches!(
                self.state(),
                AnimState::Idle | AnimState::Walk | AnimState::Run
            )
            && self.cued_move().is_none();
        let step = self
            .gaze_at_ms
            .map_or(1., |at| ((now_ms - at) as f32 / 180.).clamp(0., 1.));
        self.shield_share = if ready {
            (self.shield_share + step).min(1.)
        } else {
            (self.shield_share - step).max(0.)
        };
        if self.shield_share == 0. || !strapped {
            return;
        }
        if let Some(guard) = crate::performance::Performance::for_action(
            Some(df_rig::WeaponClass::Shield),
            AnimState::Idle,
            0,
            None,
            None,
        ) {
            let held = guard.sample((now_ms * 0.001) as f32);
            let share = ease(self.shield_share);
            for bone in [
                StandardBone::LeftShoulder,
                StandardBone::LeftUpperArm,
                StandardBone::LeftLowerArm,
            ] {
                pose.set_rotation(bone, pose.rotation(bone).slerp(held.rotation(bone), share));
            }
            // Keep the strapped-shield wrist neutral along the forearm instead of copying
            // the idle clip's steep wrist droop.
            pose.set_rotation(
                StandardBone::LeftHand,
                pose.rotation(StandardBone::LeftHand)
                    .slerp(Quat::IDENTITY, share),
            );
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
impl Animator {
    /// Establish a reachable two-palm guard before retargeting. The
    /// creator's unarmed idle needs the same shoulder spacing as battle.
    pub(crate) fn staff_guard(pose: &mut StandardPose, mix: f32, cast: f32, breath: f32) {
        // Bare-hand counter gestures spin the shoulders across the
        // casting line. Share the turn with the hips and keep the head up.
        use StandardBone::*;
        for (bone, amount) in [
            (Spine, 0.43),
            (Chest, 0.48),
            (UpperChest, 0.45),
            (Neck, 0.50),
            (Head, 0.40),
        ] {
            pose.set_rotation(
                bone,
                pose.rotation(bone).slerp(Quat::IDENTITY, amount * mix),
            );
        }
        // Put the supporting shoulder forward as the staff lifts. Share
        // the turn down the spine and keep the gaze on the cast line.
        for (joint, yaw) in [
            (Spine, -0.25),
            (Chest, -0.39),
            (UpperChest, -0.19),
            (Neck, 0.38),
            (Head, 0.40),
        ] {
            pose.turn(joint, about(Y, yaw * cast * mix));
        }
        let share = 0.97 * mix;
        gesture_arm(
            pose,
            false,
            [1.42, 0.21 + 0.31 * cast, 0.03, 1.03 + 0.035 * breath],
            share,
        );
        gesture_arm(
            pose,
            true,
            [
                1.42,
                0.62 + 0.31 * cast,
                -0.18,
                1.38 - 0.19 * cast + 0.035 * breath,
            ],
            share,
        );
    }

    /// Set the elbows and initial hand spacing before the measured grip solve.
    /// A bare-hand spell gesture can cross the forearms. Keep the staff in
    /// both hands and lift the whole diagonal through the spell instead.
    pub(crate) fn carry_arms(
        &mut self,
        pose: &mut StandardPose,
        staff: bool,
        sword_and_shield: bool,
        release_s: Option<f32>,
        now_ms: f64,
    ) {
        let dt = self
            .carry
            .at_ms
            .replace(now_ms)
            .map_or(1., |t| ((now_ms - t) * 0.001).max(0.) as f32);
        let ready = matches!(
            self.state(),
            AnimState::Idle | AnimState::Walk | AnimState::Run
        );
        let spell = staff && matches!(self.state(), AnimState::Cast | AnimState::Ranged);
        let target = if (staff || sword_and_shield) && (ready || spell) {
            1.
        } else {
            0.
        };
        self.carry.mix += (target - self.carry.mix) * (1. - (-18. * dt).exp());
        let previous_lift = self.carry.lift;
        self.carry.lift = 0.;
        if self.carry.mix < 0.001 || !(staff || sword_and_shield) {
            return;
        }
        let breath = (now_ms * 0.0031).sin() as f32;
        if staff {
            let cast = release_s.filter(|_| spell).map_or(0., |t| {
                ease((t + 0.89) / 0.68) * (1. - ease((t - 0.13) / 0.64))
            });
            let cast = cast.max(previous_lift - dt * 2.2);
            self.carry.lift = cast;
            Self::staff_guard(pose, self.carry.mix, cast, breath);
        } else {
            // Drop the shoulder and let the forearm lead from the elbow.
            // The other arm retains the shield take.
            gesture_arm(
                pose,
                false,
                [1.35, 0.18 + 0.035 * breath, -0.06, 1.12 + 0.04 * breath],
                0.96 * self.carry.mix,
            );
        }
        self.ik_backend.solver().enforce_limits(pose);
    }

    /// Offset the ribs over the support side of the guard. Apply before
    /// retargeting and the grip solve, leaving pelvis, feet and wrists alone.
    pub(crate) fn idle_balance(
        &mut self,
        pose: &mut StandardPose,
        phase_ms: f64,
        now_ms: f64,
        free: bool,
    ) {
        use StandardBone::*;
        use df_rig::WeaponClass::*;
        let dt = self
            .carry
            .rest_ms
            .replace(now_ms)
            .map_or(1., |last| ((now_ms - last) * 0.001).clamp(0., 0.1) as f32);
        let ready = free && self.state() == AnimState::Idle && self.cued_move().is_none();
        self.carry.rest_weight = if ready {
            (self.carry.rest_weight + dt * 3.).min(1.)
        } else {
            (self.carry.rest_weight - dt * 9.).max(0.)
        };
        let weight = ease(self.carry.rest_weight) * self.engine_share() * (1. - self.close_guard);
        if weight < 0.001 || self.off_feet() {
            return;
        }
        let phase = phase_ms as f32 * (std::f32::consts::TAU / IDLE_PHASE_SPAN_MS as f32);
        let breath = (phase + now_ms as f32 * 0.0017).sin();
        let bias = phase.cos();
        let twist = (bias * 0.15 + breath * 0.023) * weight;
        let lean = (phase.sin() * 0.067 + breath * 0.016) * weight;
        for (bone, share) in [(Spine, 0.58), (Chest, 0.42), (Neck, -0.54), (Head, -0.46)] {
            pose.turn(bone, about(Y, twist * share) * about(Z, lean * share));
        }
        // Leave the face visible above a resting shield. Pivot the whole
        // forearm assembly through the shoulder, so the strap stays attached
        // on short and tall rigs. An actual block retains its authored pose.
        if self.shield_share > 0.01 {
            let p = pose.rotation(LeftShoulder);
            let lower = about(X, 0.42 * weight * self.shield_share);
            pose.set_rotation(
                LeftUpperArm,
                (p.inverse() * lower * p * pose.rotation(LeftUpperArm)).normalized(),
            );
        }
        let class = self.engine_weapon().flatten();
        let heavy = class == Some(TwoHandedHafted);
        if heavy
            || matches!(
                class,
                Some(OneHandedBlade | OneHandedHafted | Dagger | Wand)
            )
        {
            // Lower the pair together on a heavy prop. For short grips
            // counterpose the free elbow and leave a strapped arm alone.
            for (arm, shoulder, side) in [
                (RightUpperArm, RightShoulder, 1.),
                (LeftUpperArm, LeftShoulder, -1.),
            ] {
                if side < 0. && !heavy && self.shield_share > 0.01 {
                    continue;
                }
                let turn = if heavy {
                    about(X, 0.32 * weight)
                } else {
                    about(X, (side * bias * 0.27 + breath * 0.04) * weight)
                        * about(Y, -side * (0.10 + 0.13 * phase.sin()) * weight)
                };
                let p = pose.rotation(shoulder);
                pose.set_rotation(
                    arm,
                    (p.inverse() * turn * p * pose.rotation(arm)).normalized(),
                );
            }
        }
    }

    pub(crate) fn guard_share(&self) -> f32 {
        self.close_guard * self.low_guard
    }

    pub(crate) fn carry_weights(&self) -> (f32, f32) {
        (self.carry.mix, self.carry.lift)
    }
}

impl Animator {
    /// The feed sequence supplied by the battle when the current action was queued.
    pub fn action_sequence(&self) -> u64 {
        self.playing.variant
    }

    /// Clip-space playback time in seconds for the currently playing action, when one is active.
    pub fn action_clip_time_s(&self, now_ms: f64) -> Option<f32> {
        let clip = self.playing.clip.as_ref()?;
        let elapsed_s = ((now_ms - self.playing.started_ms).max(0.0) / 1000.0) as f32;
        let t = clip.from_s.unwrap_or(0.0) + elapsed_s * self.playing.rate;
        Some(if self.rolling() { roll_time(t) } else { t })
    }

    /// The clip metadata of the currently playing motion, when it plays a clip.
    pub fn playing_clip(&self) -> Option<&ClipEntry> {
        self.playing.clip.as_ref()
    }

    /// Sets whether this figure should hold a crouched combat stance.
    pub fn set_crouching(&mut self, crouching: bool) {
        self.crouching = crouching;
    }

    /// Whether a finite one-shot action is currently in progress or queued at `now_ms`.
    pub fn is_acting(&self, now_ms: f64) -> bool {
        !self.queued.is_empty()
            || self
                .playing
                .until_ms
                .is_some_and(|until_ms| now_ms < until_ms)
            || self
                .engine
                .as_ref()
                .is_some_and(EngineDriver::playing_one_shot)
    }

    /// Whether the figure is acting now or finished a finite action within `window_ms`.
    pub fn recently_acted(&self, now_ms: f64, window_ms: f64) -> bool {
        self.is_acting(now_ms)
            || self
                .last_action_end_ms
                .is_some_and(|ended| now_ms >= ended && now_ms - ended < window_ms)
    }

    /// How far the figure has lain down, 0 standing to 1 lying.
    pub fn lie_share(&self) -> f32 {
        self.lie_share
    }

    /// Keep the defensive step on the motion machine's reaction clock.
    /// The table can return to idle before the recovering boot lands.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn stagger_step(
        &self,
        now_ms: f64,
        height: f32,
        heading: f32,
    ) -> Option<sole_contact::Advance> {
        let key = self.cued_move()?;
        if !(key.starts_with("flinch") || key.starts_with("stagger"))
            || !matches!(self.playing.state, AnimState::Idle | AnimState::Hurt)
            || self.guard_before_hit.is_none()
            || self.off_feet()
        {
            return None;
        }
        let age = self.engine.as_ref()?.move_elapsed_s(now_ms);
        (age < 0.96).then(|| {
            sole_contact::Advance::catch_step(age, height, heading, key.ends_with("_left"))
        })
    }

    /// The heading the figure faces, turned smoothly toward the one it was given.
    pub fn heading(&self) -> Option<f32> {
        self.heading
    }

    pub fn gait_phases(&self) -> Option<df_anim::FootPhases> {
        self.engine
            .as_ref()
            .filter(|e| e.share() >= 0.5)
            .map(|e| e.phases)
    }

    /// Moves the animation on to `now_ms` with this frame's `input`, and returns the changes
    /// of state it made.
    pub fn update(
        &mut self,
        manifest: &ModelManifest,
        clips: &BTreeMap<String, StandardClip>,
        input: &FigureInput,
        now_ms: f64,
    ) -> Vec<StateChange> {
        self.update_travel(manifest, clips, input, now_ms, None)
    }

    pub(crate) fn update_travel(
        &mut self,
        manifest: &ModelManifest,
        clips: &BTreeMap<String, StandardClip>,
        input: &FigureInput,
        now_ms: f64,
        travel: Option<(crate::motion::Travel, f32)>,
    ) -> Vec<StateChange> {
        let elapsed_s = (now_ms - self.last_ms.unwrap_or(now_ms)).max(0.0) as f32 / 1000.0;
        self.last_ms = Some(now_ms);
        let mut changes = Vec::new();
        let standing = input.pose == Pose::Standing;
        let flashed = input.flash >= FLASH_STARTS && self.flash < FLASH_STARTS;
        self.flash = input.flash;
        if flashed && standing {
            self.impact_ms = Some(now_ms);
        } else if !standing {
            self.impact_ms = None;
            self.guard_before_hit = None;
        }
        if let Some((by_ms, variant)) = self.hurt_by_ms
            && (flashed || now_ms >= by_ms)
        {
            self.hurt_by_ms = None;
            let spec = ActionSpec {
                state: AnimState::Hurt,
                at_ms: now_ms,
                variant,
            };
            self.start(manifest, clips, spec, now_ms, &mut changes);
        }
        let mut due = Vec::new();
        self.queued.retain(|&(state, at_ms, variant)| {
            let ready = at_ms <= now_ms;
            if ready {
                due.push(ActionSpec {
                    state,
                    at_ms,
                    variant,
                });
            }
            !ready
        });
        for spec in due.into_iter().filter(|_| standing) {
            self.start(manifest, clips, spec, now_ms, &mut changes);
        }
        let mut driver_frame = DriverFrame {
            now_ms,
            elapsed_s,
            speed_m_s: 0.0,
            standing: standing && self.lie_share == 0.0,
            clips_act: false,
        };
        if let Some(mut engine) = self.engine.take() {
            let begun = engine.begin_due(&driver_frame, &mut self.motion_log);
            // The table keeps the state and time of an act the machine shows.
            for (state, variant, at_ms) in begun.replaced {
                let flinch_ms = self.flinch_ms;
                let spec = ActionSpec {
                    state,
                    at_ms,
                    variant,
                };
                self.start(manifest, clips, spec, now_ms, &mut changes);
                self.flinch_ms = flinch_ms;
                self.cued_ms = Some(at_ms);
            }
            for (state, variant, at_ms) in begun.refused {
                let spec = ActionSpec {
                    state,
                    at_ms,
                    variant,
                };
                self.start(manifest, clips, spec, now_ms, &mut changes);
            }
            driver_frame.speed_m_s = input.moving.map_or(0.0, |pace| {
                (f64::from(engine.square_m()) * 1000.0 / pace.step_ms.max(1.0)) as f32
            });
            if let Some((travel, _)) = travel {
                driver_frame.speed_m_s = travel.speed_m_s;
            }
            self.engine = Some(engine);
        }
        let base = match input.pose {
            Pose::Dead => AnimState::Death,
            Pose::Down => AnimState::Down,
            Pose::Prone => AnimState::Prone,
            Pose::Standing => input.moving.map_or(AnimState::Idle, |pace| pace.state),
        };
        let acting = self
            .playing
            .until_ms
            .is_some_and(|until_ms| now_ms < until_ms);
        // A fall held on the floor stays there while the figure lies: down becoming dead plays
        // the same clip not again, and down becoming prone (healed, still lying) does not swap
        // to the procedural lie, which would pop the body up and lay it down again.
        let lies = matches!(base, AnimState::Down | AnimState::Death | AnimState::Prone);
        let held_fall = self.playing.clip.as_ref().is_some_and(|clip| clip.hold)
            && self.playing.until_ms.is_none()
            && (lies
                || manifest
                    .resolve_for(&self.profile, base, 0)
                    .is_some_and(|resolved| resolved.motion == self.playing.motion));
        if held_fall {
            self.playing.state = base;
        } else if (!acting || !standing)
            && (self.playing.state != base || self.playing.until_ms.is_some())
        {
            let rate = input.moving.map_or(1.0, |pace| pace.rate);
            let spec = ActionSpec {
                state: base,
                at_ms: now_ms,
                variant: 0,
            };
            self.switch(manifest, spec, rate, None, &mut changes);
        }
        if let Some(pace) = input.moving.filter(|pace| pace.state == self.playing.state) {
            self.playing.rate = pace.rate;
            if let Some((travel, square_m)) = travel {
                // The clip fallback uses the same odometer as the loaded
                // machine. Preserve the authored rate and move its origin.
                self.playing.started_ms =
                    now_ms - pace.step_ms * f64::from(travel.distance_m / square_m.max(1e-3));
            }
        }
        let lying = self.playing.motion == Motion::Procedural(Procedural::Lie);
        let step = (f64::from(elapsed_s) * 1000.0 / LIE_MS) as f32;
        self.lie_share = if lying {
            (self.lie_share + step).min(1.0)
        } else {
            (self.lie_share - step).max(0.0)
        };
        // An action whose clip stands side-on (a bow) turns the figure off its aim while it plays.
        let turn = self
            .playing
            .clip
            .as_ref()
            .filter(|_| {
                self.playing
                    .until_ms
                    .is_some_and(|until_ms| now_ms < until_ms)
            })
            .filter(|_| self.playing.performance.is_none())
            .filter(|_| self.cued_ms != Some(self.playing.started_ms))
            .map_or(0.0, |clip| clip.turn_deg.to_radians());
        let wanted = input.heading + turn;
        self.heading = Some(match self.heading {
            None => wanted,
            Some(heading) => turn_toward(heading, wanted, TURN_RADIANS_PER_S * elapsed_s),
        });
        let acts = self
            .playing
            .until_ms
            .is_some_and(|until_ms| now_ms < until_ms)
            && self.cued_ms != Some(self.playing.started_ms);
        let layered = standing
            && self.lie_share == 0.0
            && acts
            && input.moving.is_some()
            && is_upper_body_action(self.playing.state);
        let layer_rate = if layered {
            1000.0 / 110.0
        } else {
            1000.0 / 170.0
        };
        let layer_step = elapsed_s * layer_rate;
        self.upper_layer_weight = if layered {
            (self.upper_layer_weight + layer_step).min(1.0)
        } else {
            (self.upper_layer_weight - layer_step).max(0.0)
        };
        let crouch_goal = standing && self.lie_share == 0.0 && self.crouching;
        let crouch_step = elapsed_s * (1000.0 / 180.0);
        self.crouch_weight = if crouch_goal {
            (self.crouch_weight + crouch_step).min(1.0)
        } else {
            (self.crouch_weight - crouch_step).max(0.0)
        };
        if let Some(engine) = &mut self.engine {
            let flinches = self
                .flinch_ms
                .is_some_and(|started_ms| (0.0..FLINCH_MS).contains(&(now_ms - started_ms)));
            driver_frame.standing = standing && self.lie_share == 0.0;
            driver_frame.clips_act = (acts && !layered) || flinches;
            engine.advance(&driver_frame, &mut self.motion_log);
        }
        changes
    }

    /// Starts action or reaction `spec` (a flinch is laid over the base).
    fn start(
        &mut self,
        manifest: &ModelManifest,
        clips: &BTreeMap<String, StandardClip>,
        spec: ActionSpec,
        now_ms: f64,
        changes: &mut Vec<StateChange>,
    ) {
        let Some(resolved) = manifest.resolve_for(&self.profile, spec.state, spec.variant) else {
            return;
        };
        if resolved.motion == Motion::Procedural(Procedural::Flinch) {
            self.flinch_ms = Some(now_ms);
            changes.push(StateChange {
                from: self.playing.state,
                to: spec.state,
                resolved,
                at_ms: now_ms,
                duration_ms: FLINCH_MS,
            });
            return;
        }
        let length_ms = motion_ms(manifest, &resolved.motion, clips).unwrap_or(0.0);
        self.switch(
            manifest,
            spec,
            action_rate(manifest, &resolved.motion),
            Some(spec.at_ms + length_ms),
            changes,
        );
    }

    /// Fades from what plays to `spec`.
    fn switch(
        &mut self,
        manifest: &ModelManifest,
        spec: ActionSpec,
        rate: f32,
        until_ms: Option<f64>,
        changes: &mut Vec<StateChange>,
    ) {
        let Some(resolved) = manifest.resolve_for(&self.profile, spec.state, spec.variant) else {
            return;
        };
        let next = Playing {
            variant: spec.variant,
            performance: None,
            state: spec.state,
            clip: clip_entry(manifest, &resolved.motion),
            motion: resolved.motion.clone(),
            started_ms: spec.at_ms,
            rate,
            until_ms,
        };
        changes.push(StateChange {
            from: self.playing.state,
            to: spec.state,
            resolved,
            at_ms: spec.at_ms,
            duration_ms: until_ms.map_or(0.0, |until_ms| until_ms - spec.at_ms),
        });
        self.switch_to(next, spec.at_ms);
    }

    /// Plays `next` from `at_ms`, switching from what plays now and from any switch it was
    /// still settling from.
    fn switch_to(&mut self, next: Playing, at_ms: f64) {
        let from = std::mem::replace(&mut self.playing, next);
        if let Some(ended) = from.until_ms {
            self.last_action_end_ms = Some(ended.min(at_ms));
        }
        let prior = still_settling(self.fading.take(), at_ms - MOTION_FRAME_MS, 1);
        self.fading = Some(Box::new(Fade {
            from,
            since_ms: at_ms,
            prior,
        }));
    }

    /// The figure's standard pose at `now_ms`, on a rig whose bind pose is `bind`.
    pub fn pose(
        &self,
        clips: &BTreeMap<String, StandardClip>,
        bind: &StandardPose,
        now_ms: f64,
    ) -> StandardPose {
        self.pose_breathing(clips, bind, now_ms, 0.0)
    }

    /// [`Animator::pose`] with the idle loop run on by `breath_ms` (`pause::PauseClock::
    /// breath_ms`): while the battle is paused its clock stands still, and an idle figure keeps
    /// breathing on the page's.
    pub fn pose_breathing(
        &self,
        clips: &BTreeMap<String, StandardClip>,
        bind: &StandardPose,
        now_ms: f64,
        breath_ms: f64,
    ) -> StandardPose {
        let driven = self
            .engine
            .as_ref()
            .map(|engine| (ease(engine.share()), engine.pose()))
            .filter(|(share, _)| *share > 0.0);
        let clock = MotionClock {
            clips,
            bind,
            breath_ms,
        };
        if let Some((share, engine_pose)) = driven
            && share >= 1.0
        {
            let mut pose = engine_pose.clone();
            if self.upper_layer_weight > 0.0 {
                let action_pose =
                    self.motion_pose(&clock, &self.playing, self.fading.as_deref(), now_ms);
                blend_upper_body(&mut pose, &action_pose, ease(self.upper_layer_weight));
            }
            if self.crouch_weight > 0.0 {
                apply_crouch(&mut pose, ease(self.crouch_weight));
            }
            self.ik_backend.solver().enforce_limits(&mut pose);
            return pose;
        }
        let mut pose = self.motion_pose(&clock, &self.playing, self.fading.as_deref(), now_ms);
        if let Some(started_ms) = self.flinch_ms {
            let along = (now_ms - started_ms) / FLINCH_MS;
            if (0.0..1.0).contains(&along) {
                flinch(&mut pose, (PI * along as f32).sin());
            }
        }
        if self.lie_share > 0.0 {
            collapse(&mut pose, self.lie_share);
        }
        if let Some((share, engine_pose)) = driven {
            // The hand-over between the table's motion and the machine's is eased.
            let blender = self.motion_backend.blender();
            if self.upper_layer_weight > 0.0 {
                let mut layered = engine_pose.clone();
                blend_upper_body(&mut layered, &pose, ease(self.upper_layer_weight));
                pose = blender.blend(&[(&pose, 1.0 - share), (&layered, share)]);
            } else {
                pose = blender.blend(&[(&pose, 1.0 - share), (engine_pose, share)]);
            }
        }
        if self.crouch_weight > 0.0 {
            apply_crouch(&mut pose, ease(self.crouch_weight));
        }
        // No clip, blend or procedural motion bends a knee or elbow backwards.
        self.ik_backend.solver().enforce_limits(&mut pose);
        pose
    }

    /// `playing`'s pose at `now_ms`, settling from `fade` when one is still in progress: the
    /// switch is inertialized (the outgoing pose, itself settling from any earlier switch, and
    /// its velocity decay into `playing`), and getting up from a held fall eases over
    /// [`GET_UP_MS`].
    fn motion_pose(
        &self,
        clock: &MotionClock<'_>,
        playing: &Playing,
        fade: Option<&Fade>,
        now_ms: f64,
    ) -> StandardPose {
        let mut pose = clock.sample(playing, now_ms);
        let Some(fade) = fade else {
            return pose;
        };
        let elapsed_ms = now_ms - fade.since_ms;
        if elapsed_ms >= fade.length_ms() {
            return pose;
        }
        let from_at =
            |at_ms: f64| self.motion_pose(clock, &fade.from, fade.prior.as_deref(), at_ms);
        if elapsed_ms < 0.0 {
            return from_at(now_ms);
        }
        let blender = self.motion_backend.blender();
        if fade.gets_up() {
            let share = ease((elapsed_ms / GET_UP_MS) as f32);
            return blender.blend(&[(&from_at(now_ms), 1.0 - share), (&pose, share)]);
        }
        let since_ms = fade.since_ms;
        let (from_prev, from) = (from_at(since_ms - MOTION_FRAME_MS), from_at(since_ms));
        let (to, to_next) = (
            clock.sample(playing, since_ms),
            clock.sample(playing, since_ms + MOTION_FRAME_MS),
        );
        let transition = MotionTransition {
            from_prev: &from_prev,
            from: &from,
            to: &to,
            to_next: &to_next,
            frame_s: (MOTION_FRAME_MS / 1000.0) as f32,
            duration_s: (CROSSFADE_MS / 1000.0) as f32,
        };
        blender.inertialize(&transition, (elapsed_ms / 1000.0) as f32, &mut pose);
        pose
    }
}

/// What sampling a motion needs besides the motion: its clips, the rig's bind pose, and how far
/// an idle's breath runs ahead of the clock.
struct MotionClock<'a> {
    clips: &'a BTreeMap<String, StandardClip>,
    bind: &'a StandardPose,
    breath_ms: f64,
}

impl MotionClock<'_> {
    /// `playing` at `now_ms`, an idle on its breath clock.
    fn sample(&self, playing: &Playing, now_ms: f64) -> StandardPose {
        let at_ms = if playing.state == AnimState::Idle {
            now_ms + self.breath_ms
        } else {
            now_ms
        };
        let mut pose = sample(playing, self.clips, self.bind, at_ms);
        if playing.state == AnimState::Idle {
            // Auto-rigs already crouched in bind (especially the berserker
            // and ogre) straighten when driven by an upright guard. Preserve
            // flexion beyond a relaxed knee, sharing it around each knee so
            // the soles keep the orientation of the clip.
            use StandardBone::*;
            let fold = [LeftLowerLeg, RightLowerLeg]
                .map(|knee| self.bind.rotation(knee).angle_to(Quat::IDENTITY));
            let extra = (fold[0].max(fold[1]) - 21_f32.to_radians()).clamp(0., 0.31);
            if extra > 0. {
                for (thigh, shin, foot) in [
                    (LeftUpperLeg, LeftLowerLeg, LeftFoot),
                    (RightUpperLeg, RightLowerLeg, RightFoot),
                ] {
                    for (bone, angle) in [(thigh, -extra), (shin, 2. * extra), (foot, -extra)] {
                        pose.set_rotation(bone, pose.rotation(bone) * about(X, angle));
                    }
                }
            }
        }
        pose
    }
}

/// The pose at which action `state`'s effect leaves the figure (`release_ms`): its clip at the
/// release, or the strike as its blow lands; `None` for a state with no such moment.
pub fn release_pose(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    bind: &StandardPose,
    state: AnimState,
) -> Option<StandardPose> {
    release_pose_for(
        manifest,
        clips,
        bind,
        &AnimProfile::default(),
        state,
        0,
        IkBackend::default().solver(),
    )
}

/// [`release_pose`] resolved for `profile` and deterministic `variant_index`, its knees and elbows
/// guarded by `ik` (`IkSolver::enforce_limits`).
pub fn release_pose_for(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    bind: &StandardPose,
    profile: &AnimProfile,
    state: AnimState,
    variant_index: u64,
    ik: &dyn IkSolver,
) -> Option<StandardPose> {
    let mut pose = match manifest.resolve_for(profile, state, variant_index)?.motion {
        Motion::Clip(clip) => {
            let release_s = manifest.clips.get(&clip)?.release_s?;
            clips.get(&clip)?.sample(release_s, false)
        }
        Motion::Procedural(Procedural::Strike) => strike(bind, STRIKE_BLOW_SHARE),
        Motion::Procedural(_) => return None,
    };
    ik.enforce_limits(&mut pose);
    Some(pose)
}

/// How far into a fall the body tips back (0 to 1, eased): it buckles first.
fn tip_share(lie_share: f32) -> f32 {
    ease((lie_share - BUCKLE_SHARE) / (1.0 - BUCKLE_SHARE))
}

/// Fold into a low crouch under a friendly shot, keeping the ankles level.
/// The hip translation matches the loss of reach of the two leg segments.
pub fn duck(pose: &mut StandardPose, share: f32) {
    let mut drop = 0.;
    for (thigh, shin, foot) in [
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
        // The guard may already be in a deep lunge. Aim for an absolute
        // crouch, preserving knee room instead of folding the legs twice.
        let flex = pose.rotation(shin).angle_to(Quat::IDENTITY) * 0.5;
        let bend = (1.02 - flex).max(0.) * share;
        drop += 0.5 * (flex.cos() - (flex + bend).cos());
        pose.turn(thigh, about(X, -bend));
        pose.turn(shin, about(X, bend * 2.));
        pose.turn(foot, about(X, -bend));
    }
    let mut hips = pose.hips_travel();
    hips.y -= drop;
    pose.set_hips_travel(hips);
    pose.turn(StandardBone::Spine, about(Z, 0.26 * share));
    pose.turn(StandardBone::Spine, about(X, 0.49 * share));
    pose.turn(StandardBone::Chest, about(X, 0.32 * share));
    pose.turn(StandardBone::Neck, about(X, -0.09 * share));
}

/// A fall `share` of the way down (0 standing to 1 lying): the knees buckle and the hips sink
/// with the feet kept on the ground, the back and head slump, then as the body tips back the
/// knees ease to a slight bend it rests with.
fn collapse(pose: &mut StandardPose, share: f32) {
    let buckle = ease(share / BUCKLE_SHARE);
    let tip = tip_share(share);
    let knee = BUCKLE_KNEE_RADIANS * buckle * (1.0 - tip) + LYING_KNEE_RADIANS * tip;
    let hip = knee * 0.55;
    for (upper, lower, splay) in [
        (StandardBone::LeftUpperLeg, StandardBone::LeftLowerLeg, 1.0),
        (
            StandardBone::RightUpperLeg,
            StandardBone::RightLowerLeg,
            -1.0,
        ),
    ] {
        pose.turn(upper, about(X, -hip) * about(Z, splay * 0.06 * tip));
        pose.turn(lower, about(X, knee));
    }
    // The hips sink by what the bent legs no longer reach (each leg half the hips' height), so
    // the feet stay down; once tipped the figure lies on its back instead.
    let reach = 0.5 * hip.cos() + 0.5 * (knee - hip).cos();
    let mut travel = pose.hips_travel();
    travel.y -= (1.0 - reach) * (1.0 - tip);
    pose.set_hips_travel(travel);
    let slump = 0.22 * buckle * (1.0 - tip);
    pose.turn(StandardBone::Spine, about(X, slump));
    pose.turn(StandardBone::Chest, about(X, slump * 0.5));
    pose.turn(StandardBone::Head, about(X, 0.25 * buckle - 0.15 * tip));
    // The arms fall loose out from the sides as it lands.
    pose.turn(StandardBone::LeftUpperArm, about(Z, 0.35 * tip));
    pose.turn(StandardBone::RightUpperArm, about(Z, -0.35 * tip));
}

/// Where an action's effect leaves the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseHand {
    /// The weapon hand.
    Right,
    /// The bow hand, held out toward the target.
    Left,
    /// Between the hands (a spell).
    Both,
}

/// Where action `state`'s effect leaves the body: a spell from between the hands, an arrow from
/// the hand held toward the target, a thrown weapon or a blow from the weapon hand (a throw plays
/// the melee swing's arm until a throw clip is bought: `thrown` falls back to `melee`).
pub fn release_hand(state: AnimState) -> ReleaseHand {
    match state {
        AnimState::Cast => ReleaseHand::Both,
        AnimState::Ranged => ReleaseHand::Left,
        _ => ReleaseHand::Right,
    }
}

/// Points on a posed figure that effects leave from and land on, in battlefield metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyAnchors {
    pub right_hand: [f32; 3],
    pub left_hand: [f32; 3],
    pub chest: [f32; 3],
    /// Orientation of the same joint, in world space, for attached props.
    pub chest_rotation: Quat,
    pub head: [f32; 3],
    /// The left shoulder (upper-arm) and elbow joints: how far the off hand reaches.
    pub left_shoulder: [f32; 3],
    pub left_elbow: [f32; 3],
}

impl BodyAnchors {
    /// Where an action's effect leaves from `hand` ([`release_hand`]).
    pub fn release(&self, hand: ReleaseHand) -> [f32; 3] {
        match hand {
            ReleaseHand::Right => self.right_hand,
            ReleaseHand::Left => self.left_hand,
            ReleaseHand::Both => {
                std::array::from_fn(|axis| (self.right_hand[axis] + self.left_hand[axis]) * 0.5)
            }
        }
    }
}

/// The anchors of a figure whose rig (profiled by `profile`) has world matrices `worlds` (in
/// its own space) and is placed by `placed`; `None` when the profile lacks a bone.
pub fn body_anchors(profile: &RigProfile, worlds: &[Mat4], placed: &Mat4) -> Option<BodyAnchors> {
    let point = |bone: StandardBone| {
        let world = worlds.get(profile.node(bone)?)?;
        Some(placed.transform_point(world.translation()).to_array())
    };
    Some(BodyAnchors {
        right_hand: point(StandardBone::RightHand)?,
        left_hand: point(StandardBone::LeftHand)?,
        chest: point(StandardBone::UpperChest)?,
        chest_rotation: (*placed * *worlds.get(profile.node(StandardBone::UpperChest)?)?)
            .rotation_quat(),
        head: point(StandardBone::Head)?,
        left_shoulder: point(StandardBone::LeftUpperArm)?,
        left_elbow: point(StandardBone::LeftLowerArm)?,
    })
}

/// How long `motion` lasts once as an action, in milliseconds; `None` for one that lasts until
/// the next.
fn motion_ms(
    manifest: &ModelManifest,
    motion: &Motion,
    clips: &BTreeMap<String, StandardClip>,
) -> Option<f64> {
    match motion {
        Motion::Clip(id) => {
            let duration_s = clips.get(id)?.duration_s();
            let (from_s, to_s) = manifest
                .clips
                .get(id)
                .map_or((0.0, duration_s), |entry| entry.window(duration_s));
            Some(f64::from((to_s - from_s) / action_rate(manifest, motion)) * 1000.0)
        }
        Motion::Procedural(Procedural::Strike) => Some(STRIKE_MS),
        Motion::Procedural(Procedural::Flinch) => Some(FLINCH_MS),
        Motion::Procedural(Procedural::Breathe | Procedural::Lie) => None,
    }
}

/// `playing`'s pose at `now_ms`.
fn sample(
    playing: &Playing,
    clips: &BTreeMap<String, StandardClip>,
    bind: &StandardPose,
    now_ms: f64,
) -> StandardPose {
    let elapsed_ms = (now_ms - playing.started_ms).max(0.0);
    if let Some(performance) = &playing.performance {
        return performance.sample((elapsed_ms / 1000.0) as f32);
    }
    match &playing.motion {
        Motion::Clip(id) => clips.get(id).map_or_else(
            || stand(bind),
            |clip| {
                let played_s = (elapsed_ms / 1000.0) as f32 * playing.rate;
                let looping = playing.until_ms.is_none();
                match &playing.clip {
                    Some(entry) => {
                        let t = entry.clip_time(played_s, clip.duration_s(), looping);
                        if playing.state == AnimState::Dodge && id == "roll_dodge" {
                            let t = roll_time(t);
                            let mut pose = clip.sample(t, false);
                            tuck_roll(&mut pose, t);
                            pose
                        } else {
                            clip.sample(t, false)
                        }
                    }
                    None => clip.sample(played_s, looping),
                }
            },
        ),
        Motion::Procedural(Procedural::Breathe) => breathe(bind, now_ms),
        Motion::Procedural(Procedural::Strike) => strike(bind, (elapsed_ms / STRIKE_MS) as f32),
        Motion::Procedural(Procedural::Flinch) => {
            let mut pose = stand(bind);
            flinch(&mut pose, (PI * (elapsed_ms / FLINCH_MS) as f32).sin());
            pose
        }
        Motion::Procedural(Procedural::Lie) => stand(bind),
    }
}

fn about(axis: Vec3, radians: f32) -> Quat {
    Quat::from_axis_angle(axis, radians)
}

const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3::UP;
const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// One side of an unarmed gesture. Drop the upper arm, then rotate it
/// around its long axis to point the elbow. Flexion stays on its hinge.
fn gesture_arm(
    pose: &mut StandardPose,
    left: bool,
    [drop, lift, roll, flex]: [f32; 4],
    weight: f32,
) {
    use StandardBone::*;
    let (side, shoulder, upper, lower, palm) = if left {
        (-1., LeftShoulder, LeftUpperArm, LeftLowerArm, LeftHand)
    } else {
        (1., RightShoulder, RightUpperArm, RightLowerArm, RightHand)
    };
    for (joint, rotation) in [
        (shoulder, about(Y, side * (0.035 + 0.055 * lift))),
        (
            upper,
            about(X, -lift) * about(Z, side * drop) * about(X, roll),
        ),
        (lower, about(Y, side * flex)),
        (palm, about(Y, -side * 0.10)),
    ] {
        pose.set_rotation(joint, pose.rotation(joint).slerp(rotation, weight));
    }
}

fn portrait_gesture(pose: &mut StandardPose, id: &str, introducing: bool, t: f32) {
    use StandardBone::*;
    let archer = matches!(id, "hero_archer" | "skeleton_5");
    let rogue =
        id.starts_with("goblin") || matches!(id, "warband_vex" | "warband_kuro" | "assassin_7");
    let signal = (rogue && id.ends_with("_2"))
        || matches!(
            id,
            "hero_wizard" | "warband_iris" | "warband_orion" | "cultist_8" | "zombie_9"
        );
    let heavy = matches!(id, "hero_barbarian" | "ogre_3" | "berserker_1");
    let phase = idle_phase_ms(id) as f32 * 0.001;
    let breath = (t * 2.8 + phase).sin();
    let turn = ease((t - 0.08) / 0.76) - 0.42 * ease((t - 1.14) / 0.55);
    let rest = [1.31, -0.07 + 0.04 * breath, 0.22, 0.40 + 0.035 * breath];
    let (right, left, twist, nod, lean) = if introducing {
        if archer {
            // Check the bracer, then lift the eyes past the shoulder.
            // The gestures lead with opposite arms across the two heroes.
            (
                [1.19, 0.29 - 0.26 * turn, 0.54, 1.03 - 0.53 * turn],
                [1.19, 0.39 + 0.15 * turn, 0.76, 1.61 + 0.20 * turn],
                -0.42 + 0.23 * turn,
                0.34 - 0.47 * turn,
                0.02,
            )
        } else if heavy {
            // Settle the shoulders and lift the gaze without a raised fist.
            (
                rest,
                rest,
                -0.17 + 0.14 * turn,
                0.27 - 0.39 * turn,
                0.10 - 0.06 * turn,
            )
        } else if signal {
            // Signal the advance with a sideways glance and an open hand.
            (
                [1.18, -0.14, 0.35, 0.70],
                [1.25, 0.49 + 0.94 * turn, 0.18, 1.36 - 0.94 * turn],
                0.38 - 0.27 * turn,
                -0.15 + 0.23 * turn,
                0.23,
            )
        } else if rogue {
            // Hunch over the leading forearm and lift the chin.
            (
                [0.89, 0.36 + 0.12 * breath, 0.84, 1.28 + 0.32 * turn],
                [1.12, 0.05, 0.28, 0.72],
                -0.37 + 0.15 * turn,
                0.10 - 0.31 * turn,
                0.30 - 0.08 * turn,
            )
        } else {
            // Drive a bent fist up in front of the shoulder, then set the chin.
            (
                [
                    1.18 - 0.30 * turn,
                    0.46 + 0.77 * turn,
                    0.28,
                    1.23 + 0.39 * turn,
                ],
                [1.08, -0.10, 0.61, 0.93 + 0.11 * breath],
                0.34 - 0.36 * turn,
                0.24 - 0.31 * turn,
                0.07 - 0.15 * turn,
            )
        }
    } else {
        // Preserve the cued victory's weight transfer and footwork. Give
        // the archer a quiet acknowledgment, the other lead a single salute.
        let lift = ease(t / 0.54) * (1. - ease((t - 1.17) / 0.98));
        if archer {
            (
                [
                    1.30,
                    0.02 + 0.22 * lift,
                    0.25 + 0.51 * lift,
                    0.5 + 1.63 * lift,
                ],
                rest,
                -0.14 * lift,
                0.20 * (t * 5.).sin() * lift,
                -0.05 * lift,
            )
        } else {
            (
                [
                    1.22 - 0.49 * lift,
                    0.06 + 1.54 * lift,
                    0.18 + 0.16 * lift,
                    0.57 + 0.87 * lift,
                ],
                [1.24, -0.08, 0.37, 0.52 + 0.31 * lift],
                -0.23 * lift,
                -0.14 * lift,
                -0.09 * lift,
            )
        }
    };
    let weight = if introducing {
        1.
    } else {
        0.88 + 0.12 * ease(t / 0.26)
    };
    gesture_arm(pose, false, right, weight);
    gesture_arm(pose, true, left, weight);
    pose.turn(Spine, about(Y, 0.45 * twist) * about(X, 0.52 * lean));
    pose.turn(
        Chest,
        about(Y, 0.55 * twist) * about(X, 0.48 * lean + 0.026 * breath),
    );
    pose.turn(Neck, about(Y, -0.43 * twist) * about(X, -0.52 * lean));
    pose.turn(
        Head,
        about(Y, -0.37 * twist + 0.10 * breath) * about(X, nod),
    );
}

/// A held guard damps arm swing. Let the opposite shoulder advance with
/// the thigh and lean into faster travel, without moving the planted hips.
/// Use the actual gait angles so turns never drift out of phase.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn balance_stride(pose: &mut StandardPose, speed: f32, height: f32) {
    let drive = ease(speed / (height.max(0.5) * 1.9));
    if drive <= 0. {
        return;
    }
    let ahead = |leg| pose.rotation(leg).rotate(-Y).z;
    let stride = ahead(StandardBone::LeftUpperLeg) - ahead(StandardBone::RightUpperLeg);
    let twist = stride.clamp(-1., 1.) * drive * 0.135;
    let lean = drive * 0.112;
    for (bone, share) in [(StandardBone::Spine, 0.52), (StandardBone::Chest, 0.48)] {
        pose.turn(bone, about(Y, twist * share) * about(X, lean * share));
    }
    pose.turn(
        StandardBone::Neck,
        about(X, -lean * 0.82) * about(Y, -twist * 0.78),
    );
}

/// Shape the wind-up and follow-through from the machine's cued move.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn carry_cut(pose: &mut StandardPose, key: &str, seconds: f32) {
    // A compact body accent belongs before foot planting. Keep the root,
    // wrist and elbow rotations from the authored take. Ease into the cut
    // and let its momentum carry the shoulders past the contact pose.
    let arc = ease((seconds + 0.23) / 0.43) * 2. - 1.;
    let weight = ease((seconds + 0.45) / 0.25) * (1. - ease((seconds - 0.16) / 0.37));
    let (yaw, bend, roll) = match key {
        "strike_right_to_left" | "slash" => (0.34 * arc, 0.04, -0.10 * arc),
        "strike_left_to_right" => (-0.34 * arc, 0.04, 0.10 * arc),
        "strike_up" | "opportunity_strike" => (-0.19 * arc, -0.15 * arc, -0.13),
        "strike_down" | "overhead_strike" => (0.05, 0.19 * arc, 0.04),
        "thrust" => (0., 0.12 * (1. - arc * arc), 0.04),
        _ => return,
    };
    for (bone, share) in [(StandardBone::Spine, 0.42), (StandardBone::Chest, 0.58)] {
        let t = share * weight;
        pose.turn(
            bone,
            about(Y, yaw * t) * about(X, bend * t) * about(Z, roll * t),
        );
    }
    pose.turn(StandardBone::Neck, about(Y, -yaw * weight * 0.62));
}

/// Leave the leading hand to the fitted motion. Tuck the unoccupied arm
/// into a counterbalance instead of spreading it out at shoulder height.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn balance_strike(pose: &mut StandardPose, seconds: f32) {
    let weight = ease((seconds + 0.43) / 0.34) * (1. - ease((seconds - 0.14) / 0.46));
    let sweep = ease((seconds + 0.24) / 0.48);
    gesture_arm(
        pose,
        true,
        [0.95, 0.25 - 0.71 * sweep, 0.22, 1.17 - 0.38 * sweep],
        0.86 * weight,
    );
}

/// The rig standing as it was modelled, arms hanging at its sides, elbows a little bent.
pub fn stand(bind: &StandardPose) -> StandardPose {
    let mut pose = bind.clone();
    pose.set_rotation(StandardBone::LeftUpperArm, about(Z, -ARMS_DOWN_RADIANS));
    pose.set_rotation(StandardBone::RightUpperArm, about(Z, ARMS_DOWN_RADIANS));
    pose.set_rotation(StandardBone::LeftLowerArm, about(Y, -ELBOW_RADIANS));
    pose.set_rotation(StandardBone::RightLowerArm, about(Y, ELBOW_RADIANS));
    pose
}

/// Standing, breathing at `now_ms`.
fn breathe(bind: &StandardPose, now_ms: f64) -> StandardPose {
    let mut pose = stand(bind);
    let breath = (std::f64::consts::TAU * now_ms / BREATH_PERIOD_MS).sin() as f32;
    let lift = about(X, -BREATH_RADIANS * 0.5 * breath);
    pose.turn(StandardBone::Chest, lift);
    pose.turn(StandardBone::UpperChest, lift);
    pose
}

fn ease(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// A weapon blow `along` of the way through (0 to 1), kept inside the joints' natural reach so the
/// skin never stretches: the right upper arm lifts forward to below shoulder height with
/// the elbow bent and the hand by the ear, the hips and spine turning back; then the arm chops
/// forward and down as the elbow straightens and the hips, spine and chest turn and lean into
/// the blow; then it settles back to standing.
fn strike(bind: &StandardPose, along: f32) -> StandardPose {
    let mut pose = stand(bind);
    let rest_arm = (
        pose.rotation(StandardBone::RightUpperArm),
        pose.rotation(StandardBone::RightLowerArm),
    );
    // Directions in the standing body's frame (+X left, +Y up, +Z ahead), whatever way the rig's
    // collarbone points: the upper arm ahead and a little out, 25 degrees below level (a lift
    // of about 65 degrees from hanging, mostly forward so sleeves and cloaks stay on the body),
    // the forearm up by the head.
    let shoulder = body_turn(&pose, StandardBone::RightShoulder);
    // On the way up the elbow bends first, the forearm ahead, so it only ever bends as an elbow
    // does.
    let lifting = arm_toward(
        shoulder,
        Vec3::new(-0.3, -0.8, 0.45),
        Vec3::new(-0.15, 0.05, 0.99),
    );
    let cocked = arm_toward(
        shoulder,
        Vec3::new(-0.2, -0.3, 0.65),
        Vec3::new(-0.1, 0.95, -0.2),
    );
    // Halfway down the forearm swings ahead of the elbow as it straightens.
    let chopping = arm_toward(
        shoulder,
        Vec3::new(-0.2, -0.45, 0.85),
        Vec3::new(-0.1, 0.3, 0.95),
    );
    // The upper arm about 40 degrees below level ahead, the forearm almost straight on from it.
    let struck = arm_toward(
        shoulder,
        Vec3::new(-0.15, -0.6, 0.78),
        Vec3::new(-0.05, -0.5, 0.86),
    );
    let between = |from: (Quat, Quat), to: (Quat, Quat), share: f32| {
        (from.0.slerp(to.0, share), from.1.slerp(to.1, share))
    };
    // The turn of the hips and spine about the vertical (+ brings the right shoulder ahead) and
    // the lean forward.
    let ((upper, lower), twist, lean) = if along < 0.4 {
        let share = ease(along / 0.4);
        let arm = if along < 0.2 {
            between(rest_arm, lifting, ease(along / 0.2))
        } else {
            between(lifting, cocked, ease((along - 0.2) / 0.2))
        };
        (arm, -0.16 * share, -0.04 * share)
    } else if along < STRIKE_BLOW_SHARE {
        let share = ease((along - 0.4) / (STRIKE_BLOW_SHARE - 0.4));
        let arm = if along < 0.5 {
            between(cocked, chopping, ease((along - 0.4) / 0.1))
        } else {
            between(
                chopping,
                struck,
                ease((along - 0.5) / (STRIKE_BLOW_SHARE - 0.5)),
            )
        };
        (arm, -0.16 + 0.32 * share, -0.04 + 0.16 * share)
    } else {
        let share = ease((along - STRIKE_BLOW_SHARE) / (1.0 - STRIKE_BLOW_SHARE));
        (
            between(struck, rest_arm, share),
            0.16 * (1.0 - share),
            0.12 * (1.0 - share),
        )
    };
    pose.set_rotation(StandardBone::RightUpperArm, upper);
    pose.set_rotation(StandardBone::RightLowerArm, lower);
    // The hips take a fifth of the turn, the legs kept where they stand; the spine and chest
    // the rest, with the lean.
    let hips = about(Y, twist * 0.2);
    pose.turn(StandardBone::Hips, hips);
    for leg in [StandardBone::LeftUpperLeg, StandardBone::RightUpperLeg] {
        pose.turn(leg, hips.inverse());
    }
    let torso = about(Y, twist * 0.4) * about(X, lean * 0.5);
    pose.turn(StandardBone::Spine, torso);
    pose.turn(StandardBone::Chest, torso);
    pose
}

/// How `bone` is turned in the body: its parents' turns and its own, from the hips down.
fn body_turn(pose: &StandardPose, bone: StandardBone) -> Quat {
    let own = pose.rotation(bone);
    bone.parent()
        .map_or(own, |parent| body_turn(pose, parent) * own)
}

/// The right arm's rotations (upper, lower) that point its upper arm along `upper` and its
/// forearm along `forearm` in the body, below a collarbone turned `shoulder` in it, each the
/// shortest turn from rest so the arm never twists about itself.
fn arm_toward(shoulder: Quat, upper: Vec3, forearm: Vec3) -> (Quat, Quat) {
    let rest = StandardBone::RightUpperArm.rest_direction();
    let upper_turn = Quat::from_to(rest, shoulder.inverse().rotate(upper));
    let upper_turn_in_body = shoulder * upper_turn;
    let forearm_turn = Quat::from_to(
        StandardBone::RightLowerArm.rest_direction(),
        upper_turn_in_body.inverse().rotate(forearm),
    );
    (upper_turn, forearm_turn)
}

/// The second breath after contact. The planted pelvis and feet stay fixed.
pub(crate) fn settle_hit(pose: &mut StandardPose, age_ms: f32) {
    let weight = ease((age_ms - 215.) / 580.) * (1. - ease((age_ms - 1450.) / 1590.));
    if weight == 0. {
        return;
    }
    let shift = (age_ms * 0.0039).sin();
    pose.turn(
        StandardBone::Spine,
        about(X, weight * (0.13 + 0.05 * shift)),
    );
    pose.turn(StandardBone::Chest, about(Y, -0.18 * weight));
    pose.turn(StandardBone::Neck, about(X, weight * (0.18 - 0.12 * shift)));
    pose.turn(StandardBone::Head, about(Y, 0.16 * weight * shift));
}

/// A parry for two long weapons. Both rigs solve to the same crossing,
/// off the centreline so the follow-through cannot sweep through a torso.
/// The contact is on the metal below the tip, leaving both points visible.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Crossing {
    pub point: Vec3,
    pub share: f32,
}

#[cfg(any(target_arch = "wasm32", test))]
impl Crossing {
    pub fn applies(line: &crate::wire::FeedLine) -> bool {
        let Some(target) = crate::motion::Aim::action_target(line) else {
            return false;
        };
        line.cue
            .as_ref()
            .is_some_and(|cue| cue.kind == crate::wire::CueKind::Melee)
            && line
                .shots
                .iter()
                .any(|s| s.target == target && s.hit == Some(false))
            && line.motions.iter().any(|m| {
                !m.stop
                    && Some(&m.actor) == line.actor.as_ref()
                    && m.weapon_class.as_deref() == Some("polearm")
            })
            && line.motions.iter().any(|m| {
                !m.stop
                    && m.actor == target
                    && m.motion.as_deref() == Some("parry")
                    && m.weapon_class.as_deref() == Some("polearm")
            })
    }

    pub const EDGE_SHARE: f32 = 0.67;

    /// Use the rendered edges after elbow and grip correction. Reject a
    /// missing, stowed or late prop instead of flashing in empty space.
    pub fn contact(
        self,
        a: crate::weapons::WeaponAnchors,
        b: crate::weapons::WeaponAnchors,
    ) -> Option<[f32; 3]> {
        let edge = |w: crate::weapons::WeaponAnchors| {
            Vec3::from_array(w.grip_world_pos)
                .lerp(Vec3::from_array(w.tip_world_pos), Self::EDGE_SHARE)
        };
        let (a, b) = (edge(a), edge(b));
        let mid = a.lerp(b, 0.5);
        ((a - b).length() < 0.16 && (mid - self.point).length() < 0.24).then(|| mid.to_array())
    }

    pub fn between(
        attacker: (Vec3, f32),
        defender: (Vec3, f32),
        offset_s: f32,
    ) -> Option<[Self; 2]> {
        let (a, ah) = attacker;
        let (b, bh) = defender;
        let u = ease((offset_s + 0.33) / 0.315) * (1. - ease((offset_s - 0.56) / 0.46));
        if u <= 0. {
            return None;
        }
        let gap = Vec3::new(b.x - a.x, 0., b.z - a.z);
        let dir = gap.normalized()?;
        let side = Vec3::new(dir.z, 0., -dir.x);
        let span = ah.min(bh);
        let forward = (gap.length() * bh / (ah + bh)).min(bh * 0.65);
        // Cross high with the haft in front of each chest. Once the steel
        // meets, the attacking edge rebounds and the guard presses outward.
        let sweep = ease((offset_s + 0.18) / 0.32);
        // The authored solo clips pass through the other fighter's
        // waist after the bind. Keep the two edges on their own sides
        // until both performers have started returning to guard.
        let away = ease((offset_s - 0.055) / 0.28);
        let mut point = b - dir * forward - side * (span * (0.26 + 0.08 * sweep));
        point.y = (a.y + ah * 0.74).min(b.y + bh * 0.74) + span * (0.46 - 0.14 * sweep);
        let split = span * away;
        Some([
            Self {
                point: point + (Vec3::UP * 0.048 - dir * 0.235 + side * 0.60) * split,
                share: u,
            },
            Self {
                point: point + (dir * 0.26 + Vec3::UP * 0.15 - side * 0.07) * split,
                share: u,
            },
        ])
    }
}

/// A single smooth apex on the impact frame. No held plateau, even
/// when the film slows down for a critical roll.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn contact_share(seconds: f32) -> f32 {
    let duration = if seconds < 0. { 0.285 } else { 0.31 };
    1. - ease(seconds.abs() / duration)
}

/// The hand used by each unarmed take, fitted to the near side of the
/// defender's torso. Keep the approach and return on the same impact clock
/// even when the imported clip ends during the first recoil.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Punch {
    pub at_ms: f64,
    pub side: df_rig::ArmSide,
    radius: f32,
}

#[cfg(any(target_arch = "wasm32", test))]
impl Punch {
    pub fn new(motion: &str, at_ms: f64, target_height: f32) -> Option<Self> {
        let side = match motion {
            "jab" | "hook" | "unarmed_strike" => df_rig::ArmSide::Left,
            "uppercut" | "cross" => df_rig::ArmSide::Right,
            _ => return None,
        };
        Some(Self {
            at_ms,
            side,
            radius: 0.115 * target_height,
        })
    }

    pub fn distance(self, gap: Vec3, height: f32) -> Vec3 {
        let stand_off = self.radius + height * 0.315;
        let reach = gap.length();
        gap * ((reach - stand_off).clamp(0., height * 1.4) / reach.max(0.01))
    }

    pub fn goal(self, chest: Vec3, target: Vec3, height: f32) -> Vec3 {
        let mut line = target - chest;
        line.y = 0.;
        let outward = line.normalized().unwrap_or_default();
        // Tall foes take a body blow. Do not pull the shorter actor's
        // shoulder up toward a chest that is above their head.
        let mut goal = target - outward * self.radius;
        goal.y = goal
            .y
            .clamp(chest.y - height * 0.16, chest.y + height * 0.078);
        goal
    }
}

/// Preserve the held guard across an imported full-body stagger, with a fast
/// rise and slow release. The animated trunk and legs carry the impact.
pub(crate) fn brace_for_hit(
    pose: &mut StandardPose,
    guard: Option<&StandardPose>,
    age_ms: f32,
    authored: bool,
) {
    let load = ease((age_ms + 12.) / 92.) * (1. - ease((age_ms - 430.) / 870.));
    if let Some(guard) = guard {
        use StandardBone::*;
        // Restrict the wide steps in the source take to a weight shift
        // around the planted guard. Retain the original head and spine motion.
        let brace = if authored {
            1. - ease((age_ms - 1450.) / 1050.)
        } else {
            load
        };
        if authored {
            // A fitted stagger can open with the torso already arched.
            // Transfer the weight from the standing guard before allowing
            // the clip to carry the head back. The impact accent is added
            // separately, on the flash clock.
            let recoil = ease((age_ms - 6.) / 138.);
            for joint in [Spine, Chest, Neck, Head] {
                pose.set_rotation(
                    joint,
                    guard.rotation(joint).slerp(pose.rotation(joint), recoil),
                );
            }
            let support = brace;
            pose.set_hips_travel(pose.hips_travel().lerp(guard.hips_travel(), support));
            for joint in [
                Hips,
                LeftUpperLeg,
                RightUpperLeg,
                LeftLowerLeg,
                RightLowerLeg,
                LeftFoot,
                RightFoot,
            ] {
                pose.set_rotation(
                    joint,
                    pose.rotation(joint).slerp(guard.rotation(joint), support),
                );
            }
        }
        for arm in [
            LeftShoulder,
            LeftUpperArm,
            LeftLowerArm,
            LeftHand,
            RightShoulder,
            RightUpperArm,
            RightLowerArm,
            RightHand,
        ] {
            pose.set_rotation(
                arm,
                pose.rotation(arm).slerp(guard.rotation(arm), 0.93 * brace),
            );
        }
    }
    if !authored {
        // Let the impact read through a full stop and recovery even before a
        // damage cue arrives. Relax the arms against the ribcage on the return.
        let recoil = ease((age_ms + 8.) / 72.) * (1. - ease((age_ms - 206.) / 574.));
        flinch(pose, recoil * 1.62);
        pose.turn(StandardBone::RightUpperArm, about(X, 0.24 * recoil));
        pose.turn(StandardBone::LeftLowerArm, about(Y, -0.36 * recoil));
        pose.turn(StandardBone::Chest, about(Y, -0.24 * load));
        pose.turn(StandardBone::Spine, about(X, 0.26 * (load - recoil)));
    }
}

/// A recoil of the chest and head, `strength` from 0 to 1, laid over `pose`.
fn flinch(pose: &mut StandardPose, strength: f32) {
    pose.turn(StandardBone::Spine, about(X, -0.08 * strength));
    pose.turn(StandardBone::Chest, about(X, -0.15 * strength));
    pose.turn(StandardBone::Head, about(X, -0.2 * strength));
}

/// `from` turned toward `to` by at most `most` radians, the short way round.
pub fn turn_toward(from: f32, to: f32, most: f32) -> f32 {
    let difference = (to - from + PI).rem_euclid(std::f32::consts::TAU) - PI;
    from + difference.clamp(-most, most)
}

/// Keep the clip's weight transfer within the tactical square. Apply the
/// same smooth limit before, during and after the cue, including idle.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn on_square(pose: &mut StandardPose) {
    let hips = pose.hips_travel();
    let scale = 1. / (1. + (hips.x.hypot(hips.z) / 0.26).powi(2)).sqrt();
    pose.set_hips_travel(Vec3::new(hips.x * scale, hips.y, hips.z * scale));
}

/// Sample the mesh once at the extremes of each joint's weighted vertices.
/// Keeping all four weights makes long toes, hands and bulky silhouettes
/// follow the same skinning as the renderer at a fraction of a full mesh scan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SupportPoint {
    joints: [(usize, Vec3, f32); 4],
    pub(crate) leg: Option<LegSide>,
}

impl SupportPoint {
    fn sample(model: &RiggedModel, profile: &RigProfile) -> Vec<Self> {
        use StandardBone::*;
        let skin = &model.skin;
        let mesh = &model.mesh;
        let feet = [LeftFoot, LeftToes, RightFoot, RightToes].map(|bone| profile.node(bone));
        // Six axis extrema, twelve edge normals and eight corners of each bone's support hull.
        let mut best = vec![[(f32::NEG_INFINITY, usize::MAX); 42]; skin.joints.len()];
        for (i, &[x, y, z]) in mesh.positions.iter().enumerate() {
            let mut owner = 0;
            for j in 1..4 {
                if mesh.weights[i][j] > mesh.weights[i][owner] {
                    owner = j;
                }
            }
            let projections = [
                x,
                -x,
                y,
                -y,
                z,
                -z,
                x + y,
                x - y,
                -x + y,
                -x - y,
                y + z,
                y - z,
                -y + z,
                -y - z,
                x + z,
                x - z,
                -x + z,
                -x - z,
                x + y + z,
                x + y - z,
                x - y + z,
                x - y - z,
                -x + y + z,
                -x + y - z,
                -x - y + z,
                -x - y - z,
                // Shallow and steep support angles pick up the curved soles
                // between the axis and diagonal extrema on a sloped tread.
                -y * 3. + x,
                -y * 3. - x,
                -y * 3. + z,
                -y * 3. - z,
                -y + 3. * x,
                -y - 3. * x,
                -y + 3. * z,
                -y - 3. * z,
                -y * 3. + x + z,
                -y * 3. - x + z,
                -y * 3. + x - z,
                -y * 3. - x - z,
                -y + 3. * x + 3. * z,
                -y - 3. * x + 3. * z,
                -y + 3. * x - 3. * z,
                -y - 3. * x - 3. * z,
            ];
            let owner = usize::from(mesh.joints[i][owner]);
            let samples = if feet.contains(&Some(skin.joints[owner])) {
                42
            } else {
                26
            };
            for (point, score) in best[owner][..samples].iter_mut().zip(projections) {
                if score > point.0 {
                    *point = (score, i);
                }
            }
        }
        let mut out = Vec::new();
        for (joint, points) in best.into_iter().enumerate() {
            let leg = feet
                .iter()
                .position(|node| *node == Some(skin.joints[joint]))
                .map(|i| if i < 2 { LegSide::Left } else { LegSide::Right });
            let mut indices = points.map(|(_, i)| i);
            indices.sort_unstable();
            for (n, &i) in indices.iter().enumerate() {
                if i == usize::MAX || (n > 0 && i == indices[n - 1]) {
                    continue;
                }
                let p = Vec3::from_array(mesh.positions[i]);
                let joints = std::array::from_fn(|j| {
                    let k = usize::from(mesh.joints[i][j]);
                    (
                        skin.joints[k],
                        skin.inverse_binds[k].transform_point(p),
                        mesh.weights[i][j],
                    )
                });
                out.push(Self { joints, leg });
            }
        }
        out.sort_unstable_by_key(|probe| probe.leg.is_none());
        out
    }

    pub(crate) fn position(&self, worlds: &[Mat4]) -> Vec3 {
        let mut sum = Vec3::ZERO;
        for &(joint, point, weight) in &self.joints {
            if weight > 0. {
                sum = sum + worlds[joint].transform_point(point) * weight;
            }
        }
        sum
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[path = "sole_contact.rs"]
pub(crate) mod sole_contact;

/// Where a model stands in its own space, from its bind pose.
#[derive(Debug, Clone, PartialEq)]
pub struct Footing {
    pub(crate) support: Vec<SupportPoint>,
    /// The point between its feet on the ground: its hips' x and z, its lowest y.
    pub feet: [f32; 3],
    /// Its height from its lowest to its highest point.
    pub height: f32,
    /// How far it reaches behind its hips (cloak and back), which it lies on.
    pub back: f32,
    /// The height of its lowest foot joint (ankle or toes) in its bind pose.
    pub sole: f32,
    /// How far its highest point (the crown, or the hair or hat on it) stands over its head
    /// bone in its bind pose, so a name plate goes just over its own head whatever its pose or
    /// base.
    pub crown: f32,
}

/// The lowest foot joint (ankle or toes) of a rig profiled by `profile` with world matrices
/// `worlds`, in its own space; `None` when the profile has no foot.
fn lowest_foot(profile: &RigProfile, worlds: &[Mat4]) -> Option<f32> {
    [
        StandardBone::LeftFoot,
        StandardBone::LeftToes,
        StandardBone::RightFoot,
        StandardBone::RightToes,
    ]
    .into_iter()
    .filter_map(|bone| worlds.get(profile.node(bone)?))
    .map(|world| world.translation().y)
    .reduce(f32::min)
}

/// Up to this share of its height above its lower foot, a standing figure's other foot is set
/// down level with it (a crossfade, or a rig's own leg lengths under a clip bought for another,
/// leaves it hovering); the hold eases off to none at twice this, so a lifting foot steps away.
const PLANT_SHARE: f32 = 0.02;

/// Sets a still, standing figure's higher foot down level with its lower one (see
/// [`PLANT_SHARE`]) by `ik`'s leg IK, its ankle lowered and its sole kept as the clip turns it.
/// The knee bends toward its thigh's front, or the hips' front should the thigh face behind them,
/// so it never bends backwards. `locals` and `worlds` are the rig posed in its own space, updated
/// in place; run before [`ground_lift`], which then stands both feet on the base.
pub fn plant_standing_feet(
    ik: &dyn IkSolver,
    rig: &Rig,
    profile: &RigProfile,
    locals: &mut [Transform],
    worlds: &mut [Mat4],
    footing: &Footing,
) {
    let (Some(lowest), Some(hips_front)) = (
        lowest_foot(profile, worlds),
        profile.bone_front(StandardBone::Hips, worlds),
    ) else {
        return;
    };
    let band = PLANT_SHARE * footing.height;
    for (side, upper, foot, toes) in [
        (
            LegSide::Left,
            StandardBone::LeftUpperLeg,
            StandardBone::LeftFoot,
            StandardBone::LeftToes,
        ),
        (
            LegSide::Right,
            StandardBone::RightUpperLeg,
            StandardBone::RightFoot,
            StandardBone::RightToes,
        ),
    ] {
        let height = |bone| Some(worlds.get(profile.node(bone)?)?.translation().y);
        let (Some(ankle), Some(own)) = (
            profile.node(foot).and_then(|node| worlds.get(node)),
            [foot, toes].into_iter().filter_map(height).reduce(f32::min),
        ) else {
            continue;
        };
        let ankle = ankle.translation();
        let gap = own - lowest;
        if !(gap > 0.0 && gap < 2.0 * band) {
            continue;
        }
        let lowered = gap * (2.0 - gap / band).min(1.0);
        let pole = profile
            .bone_front(upper, worlds)
            .filter(|front| front.dot(hips_front) >= 0.0)
            .unwrap_or(hips_front);
        let _ = ik.solve_leg(
            &mut IkPose {
                rig,
                profile,
                locals,
                worlds,
                placed: Mat4::IDENTITY,
            },
            ankle - Vec3::UP * lowered,
            pole,
            LegIkConfig {
                side,
                ..LegIkConfig::default()
            },
        );
    }
}

/// How far up, in the model's own units, a figure posed with `worlds` moves to stay on its base.
/// Use the skin below the feet for a gait, and the entire silhouette for a
/// fallen clip. Rigs without sampled contacts retain anatomical estimates.
pub fn ground_lift(profile: &RigProfile, worlds: &[Mat4], footing: &Footing, fallen: bool) -> f32 {
    if let Some(lowest) = footing
        .support
        .iter()
        .take_while(|p| fallen || p.leg.is_some())
        .map(|p| p.position(worlds).y)
        .reduce(f32::min)
    {
        // Leave a few millimetres for corners between hull samples on a
        // tumbling body. The standing sole stays at its measured height.
        let margin = if fallen { 0.003 * footing.height } else { 0. };
        return footing.feet[1] + margin - lowest;
    }
    if !fallen {
        return lowest_foot(profile, worlds).map_or(0.0, |foot| footing.sole - foot);
    }
    let torso = [
        StandardBone::Hips,
        StandardBone::Spine,
        StandardBone::Chest,
        StandardBone::UpperChest,
    ];
    StandardBone::ALL
        .into_iter()
        .filter_map(|bone| {
            let height = worlds.get(profile.node(bone)?)?.translation().y;
            let rests_at = if torso.contains(&bone) {
                footing.feet[1] + footing.back
            } else {
                footing.sole
            };
            Some(rests_at - height)
        })
        .reduce(f32::max)
        .unwrap_or(0.0)
}

/// The hips' height, in metres, of a figure whose rig is `profile` standing `height_m` tall on
/// `footing`.
pub fn hip_height_m(profile: &RigProfile, footing: &Footing, height_m: f32) -> f32 {
    profile.hip_height_m() * height_m / footing.height.max(1e-3)
}

/// Where `model` stands in its own space: its hips over the ground, the ground at its lowest
/// point, its height and how far it reaches behind its hips.
pub fn footing(model: &RiggedModel, profile: &RigProfile) -> Footing {
    let rig = &model.rig;
    let rest: Vec<Transform> = (0..rig.len()).map(|node| rig.rest(node)).collect();
    let mut worlds = Vec::new();
    rig.world_matrices(&rest, &mut worlds);
    let hips = profile
        .node(StandardBone::Hips)
        .and_then(|node| worlds.get(node))
        .map_or(Vec3::ZERO, Mat4::translation);
    let positions = &model.mesh.positions;
    let lowest = |axis: usize| {
        positions
            .iter()
            .map(|point| point[axis])
            .fold(f32::MAX, f32::min)
    };
    let highest = |axis: usize| {
        positions
            .iter()
            .map(|point| point[axis])
            .fold(f32::MIN, f32::max)
    };
    let head = profile
        .node(StandardBone::Head)
        .and_then(|node| worlds.get(node))
        .map_or(highest(1), |world| world.translation().y);
    Footing {
        support: SupportPoint::sample(model, profile),
        feet: [hips.x, lowest(1), hips.z],
        height: highest(1) - lowest(1),
        back: (hips.z - lowest(2)).max(0.0),
        sole: lowest_foot(profile, &worlds).unwrap_or(lowest(1)),
        crown: (highest(1) - head).max(0.0),
    }
}

/// The matrix placing a model standing on `footing` on a base at `base`, facing `heading`, at
/// `scale`, `lie_share` of the way to lying on its back along its base (eased; its head away from
/// where it faces).
pub fn figure_matrix(
    base: [f32; 3],
    heading: f32,
    scale: f32,
    footing: &Footing,
    lie_share: f32,
) -> Mat4 {
    let lying = tip_share(lie_share);
    let tilt = FRAC_PI_2 * lying;
    let facing = about(Y, heading);
    let tipped = about(X, -tilt);
    // It tips back about the ground under its back, so nothing behind it sinks and its feet do
    // not rise; once down it is slid forward to lie centred on its base.
    let pivot = Vec3::new(0.0, 0.0, -footing.back * scale);
    let around = pivot - tipped.rotate(pivot);
    let centred = Vec3::new(
        0.0,
        0.0,
        lying * (footing.back + footing.height * 0.5) * scale,
    );
    let lift = FEET_LIFT_M + lying * (LYING_LIFT_M - FEET_LIFT_M);
    let placed = Transform {
        translation: Vec3::from_array(base)
            + Vec3::new(0.0, lift, 0.0)
            + facing.rotate(around + centred),
        rotation: facing * tipped,
        scale: Vec3::new(scale, scale, scale),
    };
    let to_feet = Transform {
        translation: -Vec3::from_array(footing.feet),
        ..Transform::IDENTITY
    };
    placed.matrix() * to_feet.matrix()
}

/// The log entry of `figure`'s change of state: recipe `anim:<figure>:<to>`, part
/// `from:<from>/clip:<motion>`, with `/fallback:<state>.<state>` naming the states the table fell
/// back through.
pub fn change_entry(figure: &str, change: &StateChange) -> VfxLogEntry {
    let mut part = format!(
        "from:{}/clip:{}",
        change.from.key(),
        change.resolved.motion.log_name()
    );
    if !change.resolved.fallbacks.is_empty() {
        let states: Vec<&str> = change
            .resolved
            .fallbacks
            .iter()
            .map(|state| state.key())
            .collect();
        part.push_str("/fallback:");
        part.push_str(&states.join("."));
    }
    VfxLogEntry {
        seq: 0,
        recipe: format!("anim:{figure}:{}", change.to.key()),
        part,
        phase: VfxPhase::Start,
        at_ms: change.at_ms,
        duration_ms: change.duration_ms,
        hit: None,
        play_ms: None,
    }
}

/// The log entry of `character`'s model loaded at `at_ms` in `load_ms`, `matched` of its
/// standard bones found: recipe `anim:loaded:<character>`, part `bones-<matched>-of-<all>`.
pub fn load_entry(character: &str, matched: usize, at_ms: f64, load_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: format!("anim:loaded:{character}"),
        part: format!("bones-{matched}-of-{}", df_rig::BONE_COUNT),
        phase: VfxPhase::Start,
        at_ms,
        duration_ms: load_ms,
        hit: None,
        play_ms: None,
    }
}

/// The log entry of `character`'s model failing to load at `at_ms` for `reason` (the figure
/// keeps its sprite): recipe `anim:failed:<character>`.
pub fn failure_entry(character: &str, reason: &str, at_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: format!("anim:failed:{character}"),
        part: reason.to_owned(),
        phase: VfxPhase::Start,
        at_ms,
        duration_ms: 0.0,
        hit: None,
        play_ms: None,
    }
}
