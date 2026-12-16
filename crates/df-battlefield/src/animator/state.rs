//! Core `Animator` state machine: motion scheduling, engine hand-over, and pose evaluation.

use std::collections::BTreeMap;
use std::f32::consts::PI;

use df_rig::{IkBackend, MotionBackend, StandardClip, StandardPose};

use crate::figures::Pose;
use crate::models::{AnimProfile, AnimState, ClipEntry, ModelManifest, Motion, Procedural};
use crate::motion_driver::{DriverFrame, EngineCue, EngineDriver, MotionLog};

use super::blend::{
    ActionSpec, Fade, MOTION_FRAME_MS, MotionClock, Playing, blend_upper_body,
    is_upper_body_action, motion_pose, still_settling,
};
use super::feed::{Pace, StateChange, action_rate, clip_entry, motion_ms, roll_time};
#[cfg(any(target_arch = "wasm32", test))]
use super::guard::CarryState;
use super::math::{ease, step_unit, turn_toward};
use super::procedural::{FLINCH_MS, LIE_MS, apply_crouch, collapse, flinch};

/// How long a `damage` line's flinch waits for the target's hit flash before it plays anyway.
pub const HURT_WAIT_MS: f64 = 1500.0;
/// The hit flash's strength that starts the flinch.
const FLASH_STARTS: f32 = 0.35;
/// How fast a figure turns toward its heading, in radians a second.
pub const TURN_RADIANS_PER_S: f32 = 9.0;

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

/// One figure's animation (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct Animator {
    pub(super) profile: AnimProfile,
    /// Per-state action counter cycling variant clip pools when no explicit `seq` is given.
    variant_counts: BTreeMap<AnimState, u64>,
    pub(super) playing: Playing,
    /// The switch still settling into `playing`, when one is.
    fading: Option<Box<Fade>>,
    /// Actions and timed reactions to start, each with `(state, at_ms, variant_index)`.
    queued: Vec<(AnimState, f64, u64)>,
    /// When the flinch began.
    flinch_ms: Option<f64>,
    /// A hurt waiting for its hit flash, its variant index, and when it plays without one.
    hurt_by_ms: Option<(f64, u64)>,
    flash: f32,
    pub(super) impact_ms: Option<f64>,
    pub(super) guard_before_hit: Option<StandardPose>,
    lie_share: f32,
    pub(super) heading: Option<f32>,
    pub(super) gaze: [f32; 3],
    pub(super) guard_class: Option<df_rig::WeaponClass>,
    pub(super) shield_share: f32,
    pub(super) close_guard: f32,
    pub(super) low_guard: f32,
    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) carry: CarryState,
    pub(super) gaze_at_ms: Option<f64>,
    pub(super) relaxed_since: Option<f64>,
    pub(super) portrait_start: Option<(bool, f64)>,
    last_ms: Option<f64>,
    /// The IK library behind `df_rig`'s port whose joint guard keeps every pose human.
    pub(super) ik_backend: IkBackend,
    /// The motion library behind `df_rig`'s port that blends each switch.
    motion_backend: MotionBackend,
    /// The motion machine that drives the figure, once it has one.
    pub(super) engine: Option<EngineDriver>,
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

    /// The key of the cued move the machine plays now.
    pub fn cued_move(&self) -> Option<&str> {
        self.engine.as_ref().and_then(EngineDriver::playing)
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
        self.lie_share = step_unit(self.lie_share, lying, step);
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
        self.upper_layer_weight =
            step_unit(self.upper_layer_weight, layered, elapsed_s * layer_rate);
        let crouch_goal = standing && self.lie_share == 0.0 && self.crouching;
        self.crouch_weight = step_unit(
            self.crouch_weight,
            crouch_goal,
            elapsed_s * (1000.0 / 180.0),
        );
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
                let action_pose = motion_pose(
                    self.motion_backend,
                    &clock,
                    &self.playing,
                    self.fading.as_deref(),
                    now_ms,
                );
                blend_upper_body(&mut pose, &action_pose, ease(self.upper_layer_weight));
            }
            if self.crouch_weight > 0.0 {
                apply_crouch(&mut pose, ease(self.crouch_weight));
            }
            self.ik_backend.solver().enforce_limits(&mut pose);
            return pose;
        }
        let mut pose = motion_pose(
            self.motion_backend,
            &clock,
            &self.playing,
            self.fading.as_deref(),
            now_ms,
        );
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
}
