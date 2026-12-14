//! The figure's motion state machine: which motions play, and how one hands over to the next.
//!
//! Two machines run side by side over one [`AnimMixer`]:
//!
//! * **Travel** (the whole body): stand, walk or run, chosen by the speed the caller asks for.
//!   The three are cross-blended, not switched: the blend follows the asked speed over
//!   `travel_blend_s`, mixes the stance and the gaits either side of that speed by where it lies
//!   between theirs, and plays the gaits on one stride phase (0 as the left foot lands) at the
//!   cadence that keeps the mixed stride on the ground, so a walk speeds up into a run without a
//!   foot changing step. [`TravelState`] names the nearest of the three, with hysteresis, for
//!   logs and sounds.
//! * **Action** (a layer above): a strike, cast, flinch or fall, one at a time. Standing, it
//!   takes the whole body; moving, an [`ActionBody::UpperBodyWhenMoving`] action takes only the
//!   upper body (feathered into the hips) while the legs keep walking or running: run and
//!   attack. The share follows the speed, so a figure that stops mid-swing plants into the full
//!   strike. Every entry, exit and interrupt is inertialized by the mixer.
//!
//! An action asked for while another plays ([`MotionMachine::act`]): a higher priority
//! interrupts; the same priority interrupts once the playing one has released (its blow has
//! landed: a combo) and waits its turn before that, one deep; a lower priority is refused. A
//! held action (a fall) keeps its last pose, and a looping one (a state such as lying prone or
//! standing stunned) keeps playing, until [`MotionMachine::release_hold`] or the next action.
//! An [`ActionBody::OffFeet`] action takes the body off its feet (a fall, a roll, lying): its
//! frames say so ([`MotionFrame::off_feet`]) and the caller leaves the feet alone.
//! [`MotionMachine::act_from_pose`] starts an action from a pose the machine did not make: a
//! get-up from where a ragdoll came to rest.
//!
//! The machine decides poses only. The caller owns the figure's speed (its inertia, the ground
//! ahead) and its place in the world, and plants the feet on the ground afterwards.
//!
//! A machine built by [`MotionDatabase::machine`] knows the weapon class it was built for and
//! plays the database's moves by their typed keys ([`MotionMachine::play`]). Clips are
//! right-handed; a left-handed machine ([`MotionMachine::with_handedness`]) plays everything
//! mirrored: its poses, its feet's phases and its stride phase come out for the mirrored
//! body, and nothing is copied.
use std::sync::Arc;

use df_rig::{StandardBone, StandardClip, StandardPose, WeaponClass};

use crate::blend::{
    AnimLayer, AnimMixer, ClipPlayback, LayerBlendMode, LayerEnvelope, LayerId, LayerSource,
};
use crate::body::BodyProportions;
use crate::error::AnimError;
use crate::foot_placement::{FootPhase, FootPhases, foot_phases_of_poses};
use crate::mask::BoneMask;
use crate::motion_database::{MotionDatabase, MotionFit, MotionMove};
use crate::rotation::smoothstep;
use crate::synth::{GaitCycle, Handedness, PaceLevel, mirror};

/// How the figure is travelling: the nearest of the three to its speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TravelState {
    Stand,
    Walk,
    Run,
}

/// How long before a get-up ends the body counts as back on its feet, in seconds: the foot
/// placement takes the feet up again as the figure comes to stand, not after.
const BACK_ON_FEET_S: f32 = 0.35;
/// How much of the guard's hold the arms that carry a weapon keep while the figure travels
/// (the rest is the gait's own arm swing: a little bounce), and how much of it the upper
/// chest and the chest take, feathering the hold into the trunk.
const CARRY_ARM_SHARE: f32 = 0.85;
const CARRY_UPPER_CHEST_SHARE: f32 = 0.5;
const CARRY_CHEST_SHARE: f32 = 0.25;

/// The bones that carry a weapon of `weapon`'s class while the figure travels, each with the
/// share of the guard's hold it keeps: both arms for a class held in two hands or with a
/// shield, the bow arm for a bow, the weapon arm (the right; a left-handed figure is
/// mirrored after) for the rest, whose free arm swings with the gait. None with no weapon.
fn carry_mask(weapon: Option<WeaponClass>) -> BoneMask {
    let Some(weapon) = weapon else {
        return BoneMask::NONE;
    };
    let two_armed = weapon.default_secondary_grip_m().is_some() || weapon == WeaponClass::Shield;
    let left = two_armed || weapon == WeaponClass::Bow;
    let right = two_armed || weapon != WeaponClass::Bow;
    let arms = [(left, BoneMask::LEFT_ARM), (right, BoneMask::RIGHT_ARM)];
    let mut mask = BoneMask::NONE
        .with_bone(StandardBone::UpperChest, CARRY_UPPER_CHEST_SHARE)
        .with_bone(StandardBone::Chest, CARRY_CHEST_SHARE);
    for (_, arm) in arms.into_iter().filter(|(carries, _)| *carries) {
        for bone in StandardBone::ALL {
            if arm.weight(bone) > 0.0 {
                mask = mask.with_bone(bone, CARRY_ARM_SHARE);
            }
        }
    }
    mask
}

/// The machine's blend times and thresholds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionMachineConfig {
    /// How long the travel blend takes to follow a change of the asked speed, in seconds.
    pub travel_blend_s: f32,
    /// How long an action's entry, exit or interrupt takes to settle, in seconds.
    pub action_blend_s: f32,
    /// Below this share of the walk's speed the figure stands.
    pub stand_share: f32,
    /// How far past a threshold the speed must go to change [`TravelState`] back, as a share
    /// of that threshold.
    pub hysteresis_share: f32,
    /// The share of the walk's speed at which a moving figure's legs are wholly its gait's
    /// (below it an upper-body action reaches further down, to the whole body at a stand).
    pub legs_free_share: f32,
    /// How long each foot takes to step back under the figure after an action that moved
    /// the feet ends at a stand, in seconds (the left, then the right).
    pub settle_step_s: f32,
}

impl Default for MotionMachineConfig {
    fn default() -> Self {
        Self {
            travel_blend_s: 0.35,
            action_blend_s: 0.2,
            stand_share: 0.15,
            hysteresis_share: 0.15,
            legs_free_share: 0.5,
            settle_step_s: 0.3,
        }
    }
}

/// How much of the body an action takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionBody {
    /// Always the whole body (a fall, a roll).
    WholeBody,
    /// The whole body at a stand; the upper body, feathered into the hips, while the figure
    /// moves (a strike, a cast, a flinch).
    UpperBodyWhenMoving,
    /// Always the whole body, and it leaves its feet (a fall, a roll, lying, getting up): the
    /// caller must not plant the feet while it plays ([`MotionFrame::off_feet`]).
    OffFeet,
}

/// A motion played over the travel: a strike, cast, flinch or fall played once, or a state
/// (stunned, prone) looped until it is let go.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionAction {
    /// Its name in events and logs.
    pub id: String,
    /// Shared: an action holds its clip without copying its frames.
    pub clip: Arc<StandardClip>,
    /// Playback speed (1 is the clip's own).
    pub rate: f32,
    /// A higher one interrupts a lower one (see the module).
    pub priority: u8,
    pub body: ActionBody,
    /// When its blow lands or its spell leaves, in seconds of the clip; `None` when it has no
    /// such moment (it then counts as released from its start).
    pub release_s: Option<f32>,
    /// Whether it keeps its last pose until [`MotionMachine::release_hold`] (a fall).
    pub hold: bool,
    /// Whether its clip loops until [`MotionMachine::release_hold`] or the next action (a
    /// state). A looping action is held.
    pub looped: bool,
    /// How long its entry takes to settle, in seconds; `None` uses the machine's
    /// `action_blend_s`. Longer for a move entered from far off (a get-up, a state).
    pub blend_s: Option<f32>,
}

impl MotionAction {
    /// `clip` played once at its own speed over the upper body when moving, priority 1.
    pub fn new(id: &str, clip: impl Into<Arc<StandardClip>>) -> Self {
        Self {
            id: id.to_owned(),
            clip: clip.into(),
            rate: 1.0,
            priority: 1,
            body: ActionBody::UpperBodyWhenMoving,
            release_s: None,
            hold: false,
            looped: false,
            blend_s: None,
        }
    }

    #[must_use]
    pub fn with_rate(mut self, rate: f32) -> Self {
        self.rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        };
        self
    }

    #[must_use]
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    #[must_use]
    pub fn with_body(mut self, body: ActionBody) -> Self {
        self.body = body;
        self
    }

    #[must_use]
    pub fn with_release_s(mut self, release_s: f32) -> Self {
        self.release_s = Some(release_s);
        self
    }

    #[must_use]
    pub fn held(mut self) -> Self {
        self.hold = true;
        self
    }

    /// Loops the clip until it is let go (see [`MotionAction::looped`]).
    #[must_use]
    pub fn looping(mut self) -> Self {
        self.looped = true;
        self.hold = true;
        self
    }

    /// Sets how long its entry takes to settle (see [`MotionAction::blend_s`]); a time that
    /// is not finite and positive keeps the machine's.
    #[must_use]
    pub fn with_blend_s(mut self, blend_s: f32) -> Self {
        self.blend_s = (blend_s.is_finite() && blend_s > 0.0).then_some(blend_s);
        self
    }
}

/// What became of an asked action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActOutcome {
    /// It plays from now (interrupting whatever played).
    Started,
    /// It plays once the current action ends (replacing any action that was waiting).
    Queued,
    /// A more important action is playing.
    Refused,
}

/// A change of state, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotionEvent {
    Travel {
        from: TravelState,
        to: TravelState,
    },
    ActionStarted {
        id: String,
        /// The action it cut short.
        interrupted: Option<String>,
    },
    /// The action's blow landed or its spell left.
    ActionReleased {
        id: String,
    },
    ActionEnded {
        id: String,
    },
}

/// The action playing now.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionStatus {
    pub id: String,
    /// How far into its clip it is, in seconds (into the current turn of a looping one).
    pub clip_time_s: f32,
    pub released: bool,
    /// How much of the lower body it holds: 1 the whole body, 0 only the upper body.
    pub lower_body_share: f32,
}

/// One frame of the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionFrame {
    /// The mixed pose, in place (the caller moves the figure at `speed_m_s`).
    pub pose: StandardPose,
    pub travel: TravelState,
    /// The ground speed the travel blend is at, in metres a second: negative as the figure
    /// walks backward.
    pub speed_m_s: f32,
    /// Where the stride is, 0 to 1, 0 as the left foot lands.
    pub stride_phase: f32,
    /// The feet's phases: the travel's (both planted at a stand; in a gait a foot is planted
    /// while the ground holds its ankle, not while its heel comes down or rolls up), or the
    /// action's own while it holds most of the lower body.
    pub phases: FootPhases,
    pub action: Option<ActionStatus>,
    /// Whether the body is off its feet: an [`ActionBody::OffFeet`] action plays (and is not
    /// in the last moments of a get-up, by when the figure stands). The caller must not
    /// plant the feet on the ground; [`crate::FootPlacementFrame::off_feet`] takes it as it is.
    pub off_feet: bool,
    /// What changed since the frame before.
    pub events: Vec<MotionEvent>,
}

/// A walk or run of the travel blend.
#[derive(Debug, Clone, PartialEq)]
struct Gait {
    /// Its cycle, sampled with its loop closed (shared between the figures that travel by it).
    cycle: Arc<GaitCycle>,
    speed_m_s: f32,
    /// The share of the cycle at which its left foot lands.
    landing_share: f32,
}

impl Gait {
    /// The share of the cycle that stride `phase` plays.
    fn share(&self, phase: f32) -> f32 {
        (phase + self.landing_share).rem_euclid(1.0)
    }

    fn pose(&self, phase: f32) -> StandardPose {
        self.cycle.pose(self.share(phase))
    }

    /// The feet as the ground holds their ankles at stride `phase` ([`GaitCycle::holds`]).
    fn phases(&self, phase: f32) -> FootPhases {
        let phases = self.cycle.holds();
        let last = phases.len() - 1;
        phases[((self.share(phase) * last as f32).round() as usize).min(last)]
    }

    /// How far one cycle carries the figure, in metres.
    fn stride_m(&self) -> f32 {
        self.speed_m_s * self.cycle.duration_s()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Playing {
    action: MotionAction,
    layer: LayerId,
    clip_time_s: f32,
    released: bool,
    /// The action's own foot phases, [`ACTION_PHASE_S`] apart.
    phases: Vec<FootPhases>,
}

impl Playing {
    /// Whether the body is off its feet: an [`ActionBody::OffFeet`] action plays, until
    /// [`BACK_ON_FEET_S`] before the end of one that ends standing (a get-up; a fall or a
    /// state is held or loops, and stays off them).
    fn off_feet(&self) -> bool {
        let action = &self.action;
        let left_s = (action.clip.duration_s() - self.clip_time_s) / action.rate.max(1e-3);
        let rising = !action.hold && !action.looped && left_s <= BACK_ON_FEET_S;
        action.body == ActionBody::OffFeet && !rising
    }

    /// How far into its clip the action is: into the current turn of a looping one.
    fn clip_time_s(&self) -> f32 {
        let duration_s = self.action.clip.duration_s();
        if self.action.looped && duration_s > 0.0 {
            self.clip_time_s.rem_euclid(duration_s)
        } else {
            self.clip_time_s
        }
    }
}

/// How far apart an action's foot phases are read from its clip, in seconds.
const ACTION_PHASE_S: f32 = 1.0 / 30.0;

/// The machine (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct MotionMachine {
    config: MotionMachineConfig,
    proportions: BodyProportions,
    /// The weapon class its database moves are asked for; `None` plays the moves for any
    /// weapon.
    weapon: Option<WeaponClass>,
    handedness: Handedness,
    /// Each pace's ground speed, in metres a second, in [`PaceLevel::ALL`]'s order.
    pace_speeds_m_s: [f32; 6],
    stand: Arc<StandardClip>,
    /// Slowest first.
    gaits: Vec<Gait>,
    mixer: AnimMixer,
    travel_layer: LayerId,
    asked_speed_m_s: f32,
    speed_m_s: f32,
    stand_time_s: f32,
    stride_phase: f32,
    travel: TravelState,
    playing: Option<Playing>,
    queued: Option<MotionAction>,
    /// How long ago an action that held the legs ended, while the feet still step back.
    settling_s: Option<f32>,
    events: Vec<MotionEvent>,
}

impl MotionMachine {
    /// A machine standing as `stand` (a looping idle) that travels by `gaits` (looping walks
    /// and runs, in any order: the slowest is the walk, the rest runs), for a figure whose hips
    /// stand `hip_height_m` high. A gait must step: a clip with no planted speed or that never
    /// lifts its left foot is refused. Right-handed, with no weapon class; its paces are
    /// shares of its slowest and its fastest gait.
    pub fn new(
        stand: StandardClip,
        gaits: Vec<StandardClip>,
        hip_height_m: f32,
        config: MotionMachineConfig,
    ) -> Result<Self, AnimError> {
        let cycles = gaits
            .iter()
            .map(|clip| {
                GaitCycle::of_clip(clip, hip_height_m)
                    .map(|cycle| (clip.id().to_owned(), Arc::new(cycle)))
                    .ok_or_else(|| AnimError::NotAGait {
                        clip: clip.id().to_owned(),
                    })
            })
            .collect::<Result<Vec<_>, AnimError>>()?;
        let proportions = BodyProportions::standard(hip_height_m);
        Self::of_cycles(Arc::new(stand), cycles, proportions, config)
    }

    /// As [`MotionMachine::new`], from gait cycles already sampled (each with its clip's id),
    /// a shared stance and the figure's `proportions`: what [`MotionDatabase::machine`] builds
    /// every figure's machine from, with nothing copied.
    pub(crate) fn of_cycles(
        stand: Arc<StandardClip>,
        cycles: Vec<(String, Arc<GaitCycle>)>,
        proportions: BodyProportions,
        config: MotionMachineConfig,
    ) -> Result<Self, AnimError> {
        let hip_height_m = proportions.hip_height_m();
        let mut gaits = cycles
            .into_iter()
            .map(|(clip, cycle)| {
                let landing_share = cycle
                    .left_landing_share()
                    .ok_or(AnimError::NotAGait { clip })?;
                Ok(Gait {
                    speed_m_s: cycle.speed_hip_heights_per_s() * hip_height_m,
                    landing_share,
                    cycle,
                })
            })
            .collect::<Result<Vec<_>, AnimError>>()?;
        gaits.sort_by(|a, b| a.speed_m_s.total_cmp(&b.speed_m_s));
        let (Some(slowest), Some(fastest)) = (gaits.first(), gaits.last()) else {
            return Err(AnimError::NoGaits);
        };
        if slowest.speed_m_s <= 0.0 {
            return Err(AnimError::NoGaits);
        }
        let pace_speeds_m_s = PaceLevel::ALL.map(|pace| {
            let gait = if pace.runs() { fastest } else { slowest };
            pace.speed_share() * gait.speed_m_s
        });
        let mut mixer = AnimMixer::new(StandardPose::REST);
        let travel_layer = mixer.push(
            AnimLayer::new(
                "travel",
                LayerSource::Pose(Box::new(stand.sample(0.0, true))),
            )
            .with_envelope(LayerEnvelope {
                fade_in_s: 0.0,
                fade_out_s: 0.0,
            }),
        );
        Ok(Self {
            config,
            proportions,
            weapon: None,
            handedness: Handedness::Right,
            pace_speeds_m_s,
            stand,
            gaits,
            mixer,
            travel_layer,
            asked_speed_m_s: 0.0,
            speed_m_s: 0.0,
            stand_time_s: 0.0,
            stride_phase: 0.0,
            travel: TravelState::Stand,
            playing: None,
            queued: None,
            settling_s: None,
            events: Vec::new(),
        })
    }

    /// The machine for a figure holding a weapon of class `weapon` (`None`: none): what
    /// [`MotionMachine::play`] asks the database's moves for.
    #[must_use]
    pub fn with_weapon(mut self, weapon: Option<WeaponClass>) -> Self {
        self.weapon = weapon;
        self
    }

    /// The machine for a figure of `handedness`: a left-handed one plays every clip mirrored
    /// (see the module).
    #[must_use]
    pub fn with_handedness(mut self, handedness: Handedness) -> Self {
        self.handedness = handedness;
        self
    }

    /// The machine with these ground speeds for its paces, in metres a second, in
    /// [`PaceLevel::ALL`]'s order (its database's gaits' own).
    #[must_use]
    pub(crate) fn with_pace_speeds(mut self, pace_speeds_m_s: [f32; 6]) -> Self {
        self.pace_speeds_m_s = pace_speeds_m_s;
        self
    }

    /// The weapon class the machine plays database moves for.
    pub fn weapon(&self) -> Option<WeaponClass> {
        self.weapon
    }

    pub fn handedness(&self) -> Handedness {
        self.handedness
    }

    /// The ground speed of `pace` for this figure, in metres a second. A machine of
    /// [`MotionDatabase::machine`] uses the captured speeds with uneven run levels
    /// balanced between jog and sprint. Any other machine's paces are shares
    /// ([`PaceLevel::speed_share`]) of its slowest gait's speed (the walk's levels) and of
    /// its fastest's (the run's).
    pub fn pace_speed_m_s(&self, pace: PaceLevel) -> f32 {
        let level = PaceLevel::ALL.iter().position(|level| *level == pace);
        level.map_or(0.0, |level| self.pace_speeds_m_s[level])
    }

    /// Travels at `pace` from now (`None`: comes to a stand); the blend follows as with
    /// [`MotionMachine::set_speed`].
    pub fn set_pace(&mut self, pace: Option<PaceLevel>) {
        self.set_speed(pace.map_or(0.0, |pace| self.pace_speed_m_s(pace)));
    }

    /// Asks for `motion` of `database`, for the machine's weapon class: the whole-body form at
    /// a stand, the overlay form (the legs keep their gait) while the figure is asked to
    /// travel. `variation` chooses among the move's takes and is the caller's to own (0: the
    /// best; see [`MotionDatabase::answer`]). Which wins against a playing action is
    /// [`MotionMachine::act`]'s. Refused as
    /// [`AnimError::NoMotion`] when the database has no clip for the move, as
    /// [`AnimError::MotionNotLoaded`] (naming the clip file) when its clip has not been
    /// given to the database yet, the machine left as it was, and as
    /// [`AnimError::NotAnAction`] for a stance or a gait.
    pub fn play(
        &mut self,
        database: &MotionDatabase,
        motion: MotionMove,
        variation: u64,
    ) -> Result<ActOutcome, AnimError> {
        let fit = if self.asked_to_travel() {
            MotionFit::Overlay
        } else {
            MotionFit::WholeBody
        };
        let action = database
            .answer(self.weapon, motion, fit, variation)?
            .action()
            .ok_or(AnimError::NotAnAction { motion })?;
        Ok(self.act(action))
    }

    /// The ground speed to travel at, in metres a second; the blend follows it. A negative
    /// speed walks backward, the figure still facing ahead: the walk's stride is played
    /// back, so its feet hold the ground as they do going forward, and it goes no faster
    /// than the walk (a figure does not run backward).
    pub fn set_speed(&mut self, speed_m_s: f32) {
        self.asked_speed_m_s = if speed_m_s.is_finite() {
            speed_m_s.max(-self.gaits[0].speed_m_s)
        } else {
            0.0
        };
    }

    /// The ground speed of each gait, slowest first (the walk's, then each run's).
    pub fn gait_speeds_m_s(&self) -> Vec<f32> {
        self.gaits.iter().map(|gait| gait.speed_m_s).collect()
    }

    pub fn travel(&self) -> TravelState {
        self.travel
    }

    /// Whether the figure is asked to travel: the speed asked for is over the stand threshold,
    /// whatever the blend has reached yet.
    pub fn asked_to_travel(&self) -> bool {
        self.asked_speed_m_s.abs() > self.gaits[0].speed_m_s * self.config.stand_share
    }

    /// The id of the action playing now.
    pub fn action(&self) -> Option<&str> {
        self.playing
            .as_ref()
            .map(|playing| playing.action.id.as_str())
    }

    /// Starts `action` now from `pose`, a pose the machine did not make (where a ragdoll came
    /// to rest, in the figure's frame), in place of what it last showed: the action's entry
    /// blend (its `blend_s`) carries the body from that pose, at rest, into the clip. It cuts
    /// short whatever played and drops any waiting action.
    pub fn act_from_pose(&mut self, action: MotionAction, pose: &StandardPose) {
        self.queued = None;
        // The mixer works right-handed: a left-handed figure's pose goes in mirrored.
        let pose = match self.handedness {
            Handedness::Right => pose.clone(),
            Handedness::Left => mirror(pose),
        };
        self.mixer.resume_from(pose, None);
        self.start(action);
    }

    /// Asks for `action` (see the module for which wins).
    pub fn act(&mut self, action: MotionAction) -> ActOutcome {
        let Some(playing) = &self.playing else {
            self.start(action);
            return ActOutcome::Started;
        };
        let (current, released) = (playing.action.priority, playing.released);
        if action.priority > current || (action.priority == current && released) {
            self.start(action);
            ActOutcome::Started
        } else if action.priority == current {
            self.queued = Some(action);
            ActOutcome::Queued
        } else {
            ActOutcome::Refused
        }
    }

    /// Lets a held action go: the figure settles back into its travel (and any waiting action
    /// starts). Does nothing unless a held action plays.
    pub fn release_hold(&mut self) {
        if self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.action.hold)
        {
            self.end_playing();
        }
    }

    /// Moves the machine `dt_s` seconds on.
    pub fn advance(&mut self, dt_s: f32) -> MotionFrame {
        let dt_s = if dt_s.is_finite() { dt_s.max(0.0) } else { 0.0 };
        self.follow_speed(dt_s);
        let (pose, phases) = self.travel_pose(dt_s);
        // The layer is the machine's own: the mixer always has it.
        let _ = self.mixer.set_pose(self.travel_layer, pose);
        self.update_travel_state();
        self.advance_action(dt_s);
        let pose = self.mixer.advance(dt_s);
        // An action that holds the legs plants and lifts the feet as its own clip does.
        let phases = self
            .playing
            .as_ref()
            .filter(|playing| self.lower_body_share(playing.action.body) > 0.5)
            .and_then(|playing| {
                let sample = (playing.clip_time_s() / ACTION_PHASE_S).round() as usize;
                playing
                    .phases
                    .get(sample)
                    .or(playing.phases.last())
                    .copied()
            })
            .or_else(|| self.settling_phases(dt_s))
            .unwrap_or(phases);
        // Everything above is right-handed; a left-handed figure shows its mirror image, whose
        // left foot lands half a stride after the right-handed one's.
        let (pose, phases, stride_phase) = match self.handedness {
            Handedness::Right => (pose, phases, self.stride_phase),
            Handedness::Left => (
                mirror(&pose),
                FootPhases {
                    left: phases.right,
                    right: phases.left,
                },
                (self.stride_phase + 0.5).rem_euclid(1.0),
            ),
        };
        MotionFrame {
            pose,
            travel: self.travel,
            speed_m_s: self.speed_m_s,
            stride_phase,
            phases,
            off_feet: self.playing.as_ref().is_some_and(Playing::off_feet),
            action: self.playing.as_ref().map(|playing| ActionStatus {
                id: playing.action.id.clone(),
                clip_time_s: playing.clip_time_s(),
                released: playing.released,
                lower_body_share: self.lower_body_share(playing.action.body),
            }),
            events: std::mem::take(&mut self.events),
        }
    }

    /// The travel blend's speed follows the asked one, no faster than crosses the blend it is
    /// in (stance to walk, or one gait to the next) in `travel_blend_s`.
    fn follow_speed(&mut self, dt_s: f32) {
        let (slower, faster, _) = self.blended();
        let span = faster.speed_m_s - slower.map_or(0.0, |slower| slower.speed_m_s);
        let most = span.max(1e-3) * dt_s / self.config.travel_blend_s.max(1e-3);
        self.speed_m_s += (self.asked_speed_m_s - self.speed_m_s).clamp(-most, most);
    }

    /// The gaits either side of the blend's speed (forward or backward) and the share of the
    /// faster: `(None, walk, share)` between the stance and the walk.
    fn blended(&self) -> (Option<&Gait>, &Gait, f32) {
        let speed = self.speed_m_s.abs();
        let above = self
            .gaits
            .iter()
            .position(|gait| gait.speed_m_s >= speed)
            .unwrap_or(self.gaits.len() - 1);
        let faster = &self.gaits[above];
        match above.checked_sub(1).map(|below| &self.gaits[below]) {
            None => (None, faster, (speed / faster.speed_m_s).clamp(0.0, 1.0)),
            Some(slower) => {
                let span = (faster.speed_m_s - slower.speed_m_s).max(1e-3);
                let share = ((speed - slower.speed_m_s) / span).clamp(0.0, 1.0);
                (Some(slower), faster, share)
            }
        }
    }

    /// Moves the stance and the stride on and mixes the travel pose and its feet's phases.
    fn travel_pose(&mut self, dt_s: f32) -> (StandardPose, FootPhases) {
        self.stand_time_s += dt_s;
        let (slower, faster, share) = self.blended();
        // The mixed stride's length is the mix of the gaits' (speed x cycle time), so the
        // cadence that keeps it on the ground is the speed over that length. Under the walk's
        // speed the stride shortens with the blend toward the stance: the walk's cadence. Over
        // the fastest gait's speed its own stride turns over faster.
        // Going backward the stride is played back.
        let speed = self.speed_m_s.abs();
        let cadence_hz = match slower {
            None => speed.max(faster.speed_m_s) / faster.stride_m().max(1e-3),
            Some(slower) => {
                let length = slower.stride_m() * (1.0 - share) + faster.stride_m() * share;
                speed.max(slower.speed_m_s) / length.max(1e-3)
            }
        };
        let turned = dt_s * cadence_hz * self.speed_m_s.signum();
        let phase = (self.stride_phase + turned).rem_euclid(1.0);
        let stand = self.stand.sample(self.stand_time_s, true);
        let mixed = match slower {
            None => (
                stand.blend(&faster.pose(phase), share),
                if share < 0.5 {
                    FootPhases::STANDING
                } else {
                    faster.phases(phase)
                },
            ),
            Some(slower) => (
                slower.pose(phase).blend(&faster.pose(phase), share),
                if share < 0.5 { slower } else { faster }.phases(phase),
            ),
        };
        // A figure at a stand keeps its stride where it stopped.
        if self.speed_m_s != 0.0 {
            self.stride_phase = phase;
        }
        // A figure with a weapon carries it as it travels: the arms that hold it stay in
        // the guard's hold, over the gait's legs and hips.
        let (mut pose, phases) = mixed;
        let carry = carry_mask(self.weapon);
        for bone in StandardBone::ALL {
            let share = carry.weight(bone);
            if share > 0.0 {
                let held = pose.rotation(bone).slerp(stand.rotation(bone), share);
                pose.set_rotation(bone, held.normalized());
            }
        }
        (pose, phases)
    }

    /// Names the travel, with hysteresis at each threshold.
    fn update_travel_state(&mut self) {
        let walk = self.gaits[0].speed_m_s;
        let stands_under = walk * self.config.stand_share;
        let runs_over = self.gaits.get(1).map(|run| 0.5 * (walk + run.speed_m_s));
        let margin = 1.0 + self.config.hysteresis_share;
        let speed = self.speed_m_s.abs();
        let runs = |threshold: f32| runs_over.is_some_and(|over| speed > over * threshold);
        let to = match self.travel {
            TravelState::Stand if speed <= stands_under * margin => TravelState::Stand,
            TravelState::Stand | TravelState::Walk if runs(margin) => TravelState::Run,
            TravelState::Stand => TravelState::Walk,
            TravelState::Walk if speed < stands_under / margin => TravelState::Stand,
            TravelState::Walk => TravelState::Walk,
            TravelState::Run if runs(1.0 / margin) => TravelState::Run,
            TravelState::Run if speed < stands_under / margin => TravelState::Stand,
            TravelState::Run => TravelState::Walk,
        };
        if to != self.travel {
            self.events.push(MotionEvent::Travel {
                from: self.travel,
                to,
            });
            self.travel = to;
        }
    }

    /// How much of the lower body an action of `body` holds at the blend's speed.
    fn lower_body_share(&self, body: ActionBody) -> f32 {
        match body {
            ActionBody::WholeBody | ActionBody::OffFeet => 1.0,
            ActionBody::UpperBodyWhenMoving => {
                let free = (self.gaits[0].speed_m_s * self.config.legs_free_share).max(1e-3);
                1.0 - smoothstep(self.speed_m_s.abs() / free)
            }
        }
    }

    fn action_mask(&self, body: ActionBody) -> BoneMask {
        BoneMask::FEATHERED_UPPER.toward(BoneMask::FULL_BODY, self.lower_body_share(body))
    }

    /// Starts `action` now, cutting short whatever plays.
    fn start(&mut self, action: MotionAction) {
        let interrupted = self.playing.take().map(|playing| {
            // The layer is the machine's own.
            let _ = self.mixer.fade_out(playing.layer);
            playing.action.id
        });
        let playback = if action.looped {
            ClipPlayback::looping(Arc::clone(&action.clip))
        } else {
            ClipPlayback::once(Arc::clone(&action.clip))
        };
        let layer = self.mixer.push(
            AnimLayer::new(
                &action.id,
                LayerSource::Clip(ClipPlayback {
                    rate: action.rate,
                    ..playback
                }),
            )
            .with_mode(LayerBlendMode::Inertialized {
                blend_s: action.blend_s.unwrap_or(self.config.action_blend_s),
            })
            .with_mask(self.action_mask(action.body)),
        );
        self.events.push(MotionEvent::ActionStarted {
            id: action.id.clone(),
            interrupted,
        });
        let samples = (action.clip.duration_s() / ACTION_PHASE_S).ceil() as usize;
        let poses: Vec<StandardPose> = (0..=samples)
            .map(|sample| action.clip.sample(sample as f32 * ACTION_PHASE_S, false))
            .collect();
        let phases = foot_phases_of_poses(
            &poses,
            &self.proportions,
            ACTION_PHASE_S,
            None,
            action.looped,
        );
        let released = action.release_s.is_none();
        if released {
            self.events.push(MotionEvent::ActionReleased {
                id: action.id.clone(),
            });
        }
        self.playing = Some(Playing {
            action,
            layer,
            clip_time_s: 0.0,
            released,
            phases,
        });
    }

    /// Ends the playing action and starts the waiting one.
    fn end_playing(&mut self) {
        if let Some(playing) = self.playing.take() {
            if self.lower_body_share(playing.action.body) > 0.5 {
                self.settling_s = Some(0.0);
            }
            // The layer is the machine's own.
            let _ = self.mixer.fade_out(playing.layer);
            self.events.push(MotionEvent::ActionEnded {
                id: playing.action.id,
            });
        }
        if let Some(next) = self.queued.take() {
            self.start(next);
        }
    }

    /// The feet's phases while they step back under a standing figure after an action that
    /// moved them: the left foot swings, then the right. `None` once both have (or as soon as
    /// the figure moves off or acts again: those take the feet themselves).
    fn settling_phases(&mut self, dt_s: f32) -> Option<FootPhases> {
        let step_s = self.config.settle_step_s.max(1e-3);
        let since_s = self.settling_s? + dt_s;
        let standing = self.playing.is_none() && self.travel == TravelState::Stand;
        if !standing || since_s >= 2.0 * step_s {
            self.settling_s = None;
            return None;
        }
        self.settling_s = Some(since_s);
        let swing = FootPhase::Swing {
            progress: (since_s / step_s).fract(),
        };
        Some(if since_s < step_s {
            FootPhases {
                left: swing,
                ..FootPhases::STANDING
            }
        } else {
            FootPhases {
                right: swing,
                ..FootPhases::STANDING
            }
        })
    }

    /// Moves the playing action on: its release, its end, and how much of the body it holds.
    fn advance_action(&mut self, dt_s: f32) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        playing.clip_time_s += dt_s * playing.action.rate;
        if !playing.released
            && playing
                .action
                .release_s
                .is_some_and(|release_s| playing.clip_time_s >= release_s)
        {
            playing.released = true;
            self.events.push(MotionEvent::ActionReleased {
                id: playing.action.id.clone(),
            });
        }
        let over = playing.clip_time_s >= playing.action.clip.duration_s();
        let (layer, body, hold) = (playing.layer, playing.action.body, playing.action.hold);
        // A held action gives way at its end to one that waited for it.
        if over && (!hold || self.queued.is_some()) {
            self.end_playing();
        } else {
            // The layer is the machine's own.
            let _ = self.mixer.set_mask(layer, self.action_mask(body));
        }
    }
}
