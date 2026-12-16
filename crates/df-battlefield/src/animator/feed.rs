//! Feed-event act extraction, manifest timing/pacing queries, release poses, and VFX logs.

use std::collections::BTreeMap;

use df_rig::{IkBackend, IkSolver, StandardClip, StandardPose};

use crate::models::{
    AnimProfile, AnimState, ClipEntry, Locomotion, ModelManifest, Motion, Procedural, Resolved,
};
use crate::wire::{CueKind, FeedLine, VfxLogEntry, VfxPhase};

use super::math::ease;
use super::procedural::{FLINCH_MS, STRIKE_BLOW_SHARE, STRIKE_MS, strike};

/// The rules' event names the figures act out.
pub const ATTACK_EVENT: &str = "attack_roll";
pub const SPELL_EVENT: &str = "spell_cast";
pub const DAMAGE_EVENT: &str = "damage";
/// A turn begins (the dice tray and the sound read it too).
pub const TURN_EVENT: &str = "turn_start";

/// The Meshy take is at 30 Hz. The hips pass over the shoulders at
/// sample 29. Give the inversion more screen time without changing
/// the impact beat, clip duration, or velocities at the two blend points.
const ROLL_CONTACT_S: f32 = 29. / 30.;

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

fn pace_scaled(
    state: AnimState,
    planted_hip_heights_per_s: f32,
    hip_height_m: f32,
    square_m: f32,
    locomotion: &Locomotion,
    pace_scale: f32,
) -> Pace {
    let [shortest_ms, longest_ms] = locomotion.square_ms;
    let ground_mps = f64::from(planted_hip_heights_per_s * hip_height_m).max(1e-3);
    let natural_ms = f64::from(square_m) / ground_mps * 1000.0;
    let step_ms = (natural_ms / f64::from(pace_scale)).clamp(shortest_ms, longest_ms);
    Pace {
        state,
        step_ms,
        rate: (natural_ms / step_ms) as f32,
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
    Some(pace_scaled(
        state,
        planted,
        hip_height_m,
        square_m,
        locomotion,
        pace_scale,
    ))
}

pub(crate) fn roll_time(t: f32) -> f32 {
    let delta = t - ROLL_CONTACT_S;
    t - 0.39 * delta * (1. - ease(delta.abs() / 0.43))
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
pub(crate) fn action_rate(manifest: &ModelManifest, motion: &Motion) -> f32 {
    match motion {
        Motion::Clip(clip) => manifest.clips.get(clip).map_or(1.0, |entry| entry.speed),
        Motion::Procedural(_) => 1.0,
    }
}

/// The manifest's entry of the clip `motion` plays, when it plays one.
pub(crate) fn clip_entry(manifest: &ModelManifest, motion: &Motion) -> Option<ClipEntry> {
    match motion {
        Motion::Clip(id) => manifest.clips.get(id).cloned(),
        Motion::Procedural(_) => None,
    }
}

/// How long `motion` lasts once as an action, in milliseconds; `None` for one that lasts until
/// the next.
pub(crate) fn motion_ms(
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
    pace_scaled(
        state,
        planted_hip_heights_per_s,
        hip_height_m,
        square_m,
        locomotion,
        1.0,
    )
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
