//! How a rigged figure moves, kept free of the page so it is tested natively
//! (planning/battle-models.md, "Drawing and driving"). The feed says what each figure does
//! ([`feed_acts`]); an [`Animator`] per figure turns that, its pose and its walk into a
//! standard-skeleton pose each frame: a base state (idle breathing, a walk or run whose clip
//! speed matches the figure's pace, lying when prone, down or dead) with actions played over it
//! (a cast, a strike) and crossfaded by [`CROSSFADE_MS`], and a flinch laid on top when the hit
//! flash shows. What each state plays comes from the models manifest's table, fallbacks
//! included. Every change of state is a log line ([`change_entry`]).
use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, PI};

use df_rig::{
    Mat4, Quat, RigProfile, RiggedModel, StandardBone, StandardClip, StandardPose, Transform, Vec3,
};

use crate::figures::Pose;
use crate::models::{
    AnimProfile, AnimState, ClipEntry, Locomotion, ModelManifest, Motion, Procedural, Resolved,
};
use crate::motion::LUNGE_MS;
use crate::sprites::{FEET_LIFT_M, LYING_LIFT_M};
use crate::wire::{CueKind, FeedLine, VfxLogEntry, VfxPhase};

/// The rules' event names the figures act out.
pub const ATTACK_EVENT: &str = "attack_roll";
pub const SPELL_EVENT: &str = "spell_cast";
pub const DAMAGE_EVENT: &str = "damage";
/// A turn begins (the dice tray and the sound read it too).
pub const TURN_EVENT: &str = "turn_start";

/// How long one motion fades into the next, in milliseconds.
pub const CROSSFADE_MS: f64 = 200.0;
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
        self.step_ms * legs as f64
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
    let pace_scale = manifest.pace_scale_for(profile);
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

/// One figure's animation (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct Animator {
    profile: AnimProfile,
    /// Per-state action counter cycling variant clip pools when no explicit `seq` is given.
    variant_counts: BTreeMap<AnimState, u64>,
    playing: Playing,
    /// The motion fading out, and when its fade began.
    fading: Option<(Playing, f64)>,
    /// Actions and timed reactions to start, each with `(state, at_ms, variant_index)`.
    queued: Vec<(AnimState, f64, u64)>,
    /// When the flinch began.
    flinch_ms: Option<f64>,
    /// A hurt waiting for its hit flash, its variant index, and when it plays without one.
    hurt_by_ms: Option<(f64, u64)>,
    flash: f32,
    lie_share: f32,
    heading: Option<f32>,
    last_ms: Option<f64>,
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
            lie_share: 0.0,
            heading: None,
            last_ms: None,
        }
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
                state: AnimState::Idle,
                clip: clip_entry(manifest, &resolved.motion),
                motion: resolved.motion,
                started_ms: now_ms,
                rate: 1.0,
                until_ms: None,
            };
            let faded = std::mem::replace(&mut self.playing, next);
            self.fading = Some((faded, now_ms));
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

    /// Clip-space playback time in seconds for the currently playing action, when one is active.
    pub fn action_clip_time_s(&self, now_ms: f64) -> Option<f32> {
        let clip = self.playing.clip.as_ref()?;
        let elapsed_s = ((now_ms - self.playing.started_ms).max(0.0) / 1000.0) as f32;
        Some(clip.from_s.unwrap_or(0.0) + elapsed_s * self.playing.rate)
    }

    /// The clip metadata of the currently playing motion, when it plays a clip.
    pub fn playing_clip(&self) -> Option<&ClipEntry> {
        self.playing.clip.as_ref()
    }

    /// Whether a finite one-shot action is currently in progress at `now_ms`.
    pub fn is_acting(&self, now_ms: f64) -> bool {
        self.playing
            .until_ms
            .is_some_and(|until_ms| now_ms < until_ms)
    }

    /// How far the figure has lain down, 0 standing to 1 lying.
    pub fn lie_share(&self) -> f32 {
        self.lie_share
    }

    /// The heading the figure faces, turned smoothly toward the one it was given.
    pub fn heading(&self) -> Option<f32> {
        self.heading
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
        let elapsed_s = (now_ms - self.last_ms.unwrap_or(now_ms)).max(0.0) as f32 / 1000.0;
        self.last_ms = Some(now_ms);
        let mut changes = Vec::new();
        let standing = input.pose == Pose::Standing;
        let flashed = input.flash >= FLASH_STARTS && self.flash < FLASH_STARTS;
        self.flash = input.flash;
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
            .map_or(0.0, |clip| clip.turn_deg.to_radians());
        let wanted = input.heading + turn;
        self.heading = Some(match self.heading {
            None => wanted,
            Some(heading) => turn_toward(heading, wanted, TURN_RADIANS_PER_S * elapsed_s),
        });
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
        let faded = std::mem::replace(&mut self.playing, next);
        self.fading = Some((faded, spec.at_ms));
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
        let at = |playing: &Playing| {
            if playing.state == AnimState::Idle {
                now_ms + breath_ms
            } else {
                now_ms
            }
        };
        let mut pose = sample(&self.playing, clips, bind, at(&self.playing));
        if let Some((faded, since_ms)) = &self.fading {
            // Getting up from a held fall is a blend of its own.
            let held = faded.clip.as_ref().is_some_and(|clip| clip.hold);
            let fade_ms = if held { GET_UP_MS } else { CROSSFADE_MS };
            let share = (now_ms - since_ms) / fade_ms;
            if share < 1.0 {
                pose = sample(faded, clips, bind, at(faded)).blend(&pose, share as f32);
            }
        }
        if let Some(started_ms) = self.flinch_ms {
            let along = (now_ms - started_ms) / FLINCH_MS;
            if (0.0..1.0).contains(&along) {
                flinch(&mut pose, (PI * along as f32).sin());
            }
        }
        if self.lie_share > 0.0 {
            collapse(&mut pose, self.lie_share);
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
    release_pose_for(manifest, clips, bind, &AnimProfile::default(), state, 0)
}

/// [`release_pose`] resolved for `profile` and deterministic `variant_index`.
pub fn release_pose_for(
    manifest: &ModelManifest,
    clips: &BTreeMap<String, StandardClip>,
    bind: &StandardPose,
    profile: &AnimProfile,
    state: AnimState,
    variant_index: u64,
) -> Option<StandardPose> {
    match manifest.resolve_for(profile, state, variant_index)?.motion {
        Motion::Clip(clip) => {
            let release_s = manifest.clips.get(&clip)?.release_s?;
            Some(clips.get(&clip)?.sample(release_s, false))
        }
        Motion::Procedural(Procedural::Strike) => Some(strike(bind, STRIKE_BLOW_SHARE)),
        Motion::Procedural(_) => None,
    }
}

/// How far into a fall the body tips back (0 to 1, eased): it buckles first.
fn tip_share(lie_share: f32) -> f32 {
    ease((lie_share - BUCKLE_SHARE) / (1.0 - BUCKLE_SHARE))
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
    pub head: [f32; 3],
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
        head: point(StandardBone::Head)?,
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
    match &playing.motion {
        Motion::Clip(id) => clips.get(id).map_or_else(
            || stand(bind),
            |clip| {
                let played_s = (elapsed_ms / 1000.0) as f32 * playing.rate;
                let looping = playing.until_ms.is_none();
                match &playing.clip {
                    Some(entry) => {
                        clip.sample(entry.clip_time(played_s, clip.duration_s(), looping), false)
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

/// Where a model stands in its own space, from its bind pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Footing {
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

/// How far up, in the model's own units, a figure posed with `worlds` moves to stay on its base.
/// Standing, its lowest foot is kept as high as in its bind pose: a clip bought for another rig
/// (a crouched combat stance) bends this rig's legs a little more or less than its hips sink.
/// Fallen by a clip (`fallen`), it rests on the base by whichever joint lies lowest for its
/// thickness: a torso joint the back's depth behind the hips above the model's lowest point, a
/// limb or head joint as high as a foot joint stands. It is lowered as well as raised, so a body
/// whose root stayed up does not float with its legs in the air. 0 without those joints.
pub fn ground_lift(profile: &RigProfile, worlds: &[Mat4], footing: &Footing, fallen: bool) -> f32 {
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
