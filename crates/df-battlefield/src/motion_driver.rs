//! The motion engine behind a rigged figure's [`crate::animator::Animator`]
//! (planning/battle-models.md, "The motion engine"): df-anim's motion machine stands, walks and
//! runs the figure by the motion database and plays the moves the battle scripts cue
//! (`wire::MotionCueView`). The page owns three things here and decides nothing about the
//! battle:
//!
//! * [`MotionLibrary`]: the database as it arrives. The page reads its index, then hands it
//!   clip files as it fetches them (a figure's stance and gaits, its weapon class's moves,
//!   then any other clip when a cue first asks for it), never the whole database up front.
//! * [`fit_cue`]: a cued move fitted to the feed's time. The feed's own moments stay the
//!   authority for dice, missiles and contact: an actor's move is paced so its release falls
//!   where the act it replaces released, and a defence starts so its evasion peaks on the blow.
//! * [`EngineDriver`]: one figure's machine, advanced once a frame, with the cues waiting on
//!   it. It reports each cued move's start and end ([`MotionLog`]) for the page's log.
//!
//! A figure with no machine (no rig, clips not in yet, the manifest's driver set to `clips`)
//! never reaches this module's driver: its animator plays the manifest's clips as before.
use df_anim::{
    ActOutcome, AnimError, BodyProportions, Handedness, MotionAction, MotionArrival,
    MotionDatabase, MotionEvent, MotionFit, MotionIndex, MotionKind, MotionMachine,
    MotionMachineConfig, MotionMove,
};
use df_rig::{StandardPose, WeaponClass};

use crate::animator::Role;
use crate::models::AnimState;
use crate::wire::{MotionCueView, VfxLogEntry, VfxPhase};

/// How long the hand-over between the manifest's clips and the machine takes, in milliseconds.
const HANDOVER_MS: f32 = 200.0;
/// The most a cued move is hurried when its key moment would fall after the feed's moment. A
/// move plays at its own pace or this much faster, never slower; what the hurry cannot make up
/// is logged as lateness ([`CueFit::late_ms`]).
const HURRY_RATE: f64 = 1.25;
/// Incantations (`spell_chant`) may hurry up to this rate so their release peaks on the spell
/// effect without fast-forwarding unrelated spells.
const CHANT_HURRY_RATE: f64 = 1.85;
/// The longest step of the machine in one frame, in seconds: a tab left in the background
/// comes back to a pose, not to a fast-forward.
const LONGEST_STEP_S: f32 = 0.1;

/// A clip file of the motion database the page has yet to fetch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MotionFetch {
    /// The record's id: what [`MotionLibrary::insert`] takes.
    pub id: String,
    /// The file, in the models folder, as the index names it.
    pub file: String,
}

/// Why the library cannot give a machine or a move now.
#[derive(Debug, Clone, PartialEq)]
pub enum MotionMiss {
    /// Clip files it needs have not arrived: fetch them and ask again.
    NotLoaded(Vec<MotionFetch>),
    /// The database cannot play it at all (why, for the log: `no_move`, `unknown_move`,
    /// `unknown_class`, `not_an_action`, `no_motion`).
    Unplayable(&'static str),
}

/// A cued move as the database answers it, before it is fitted to the feed's time.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCue {
    /// The move's key.
    pub key: String,
    pub variation: u64,
    pub kind: MotionKind,
    /// The action at a stand, and the one over a walk or run (the legs keep their gait).
    pub standing: MotionAction,
    pub moving: MotionAction,
    /// When the blow lands, the spell leaves or the evasion peaks, in milliseconds of the clip.
    pub release_ms: Option<f64>,
    /// How long the clip is, in milliseconds.
    pub length_ms: f64,
}

/// The motion database on the page, filled as its clips arrive.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionLibrary {
    database: MotionDatabase,
}

fn fetches(files: Vec<df_anim::MotionFile<'_>>) -> Vec<MotionFetch> {
    files
        .into_iter()
        .map(|file| MotionFetch {
            id: file.id.to_owned(),
            file: file.file.to_owned(),
        })
        .collect()
}

impl MotionLibrary {
    /// The library of index file `json`, with no clip in yet.
    pub fn from_index(json: &[u8]) -> Result<Self, String> {
        let index = MotionIndex::from_json(json).map_err(|error| error.to_string())?;
        Ok(Self {
            database: MotionDatabase::of_index(index),
        })
    }

    /// Takes the fetched clip file of record `id`. A clip that waits for the clips it is eased
    /// onto is kept and counts as taken.
    pub fn insert(&mut self, id: &str, clip: &[u8]) -> Result<(), String> {
        match self.database.insert(id, clip) {
            Ok(MotionArrival::Ready | MotionArrival::Waiting | MotionArrival::AlreadyIn) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Shared actions can arrive with no lead time, before a fetch
    /// for the actor's current loadout could finish.
    pub fn startup_files(&self) -> Vec<MotionFetch> {
        use df_anim::CombatMove::{
            Backstep, Brace, DeathCollapse, DodgeGuard, Duck, GetUpFromBack, GetUpFromFront, Heal,
            Knockdown, Sidestep, Victory,
        };
        let files = self
            .database
            .records()
            .iter()
            .filter(|record| {
                matches!(
                    record.motion,
                    MotionMove::Combat(
                        Knockdown
                            | DeathCollapse
                            | GetUpFromBack
                            | GetUpFromFront
                            | Victory
                            | Heal
                            | Brace
                            | DodgeGuard
                            | Sidestep
                            | Duck
                            | Backstep
                    ) | MotionMove::Spell(df_anim::SpellMove::Chant)
                )
            })
            .flat_map(|record| {
                self.database.missing_for_move(
                    record.weapon_class,
                    record.motion,
                    record.variant as u64,
                )
            });
        let mut files = fetches(files.collect());
        files.sort_unstable();
        files.dedup();
        files
    }

    /// The whole-body take, shared with the physical fall and recovery.
    pub fn fall_clip(
        &self,
        movement: df_anim::CombatMove,
        variation: u64,
    ) -> Option<std::sync::Arc<df_rig::StandardClip>> {
        let answer = self
            .database
            .answer(
                None,
                MotionMove::Combat(movement),
                MotionFit::WholeBody,
                variation,
            )
            .ok()?;
        Some(std::sync::Arc::clone(answer.clip))
    }

    /// Ask for just the current wounded idle, once a figure needs it. Older
    /// indexes have none and continue with procedural fatigue alone.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn pained_idle(
        &self,
        variation: u64,
    ) -> Result<Option<std::sync::Arc<df_rig::StandardClip>>, MotionFetch> {
        match self.database.answer(
            None,
            MotionMove::PainedIdle,
            MotionFit::WholeBody,
            variation,
        ) {
            Ok(answer) => Ok(Some(std::sync::Arc::clone(answer.clip))),
            Err(AnimError::MotionNotLoaded { id, file }) => Err(MotionFetch { id, file }),
            Err(_) => Ok(None),
        }
    }

    /// The files a figure holding `weapon` needs before it can be driven: its stance and
    /// gaits, and its weapon class's own moves.
    pub fn missing_for_figure(&self, weapon: Option<WeaponClass>) -> Vec<MotionFetch> {
        let mut missing = fetches(self.database.missing_for_machine(weapon));
        if weapon.is_some() {
            let own = self
                .database
                .records()
                .iter()
                .filter(|record| record.weapon_class == weapon)
                .flat_map(|record| {
                    self.database
                        .missing_for_move(weapon, record.motion, record.variant as u64)
                });
            for file in fetches(own.collect()) {
                if !missing.contains(&file) {
                    missing.push(file);
                }
            }
        }
        missing
    }

    /// The machine of a figure whose hips stand `hip_height_m` high on the battlefield,
    /// holding `weapon` in its right hand.
    pub fn machine(
        &self,
        hip_height_m: f32,
        weapon: Option<WeaponClass>,
    ) -> Result<MotionMachine, MotionMiss> {
        self.database
            .machine(
                &BodyProportions::standard(hip_height_m),
                weapon,
                Handedness::Right,
                // Battle paths already accelerate and brake. A second
                // speed filter here makes the feet lag the visible root.
                MotionMachineConfig {
                    travel_blend_s: 0.001,
                    ..Default::default()
                },
            )
            .map_err(|error| miss(error, fetches(self.database.missing_for_machine(weapon))))
    }

    /// Cue `cue`'s move as the database answers it for the weapon class the cue names. A stop
    /// cue names no move and is unplayable here.
    pub fn resolve(&self, cue: &MotionCueView) -> Result<ResolvedCue, MotionMiss> {
        let key = cue
            .motion
            .as_deref()
            .ok_or(MotionMiss::Unplayable("no_move"))?;
        let motion = MotionMove::from_key(key).ok_or(MotionMiss::Unplayable("unknown_move"))?;
        let weapon = match cue.weapon_class.as_deref() {
            None => None,
            Some(class) => {
                Some(WeaponClass::from_key(class).ok_or(MotionMiss::Unplayable("unknown_class"))?)
            }
        };
        let (standing_fit, moving_fit) = if cue.looped {
            (MotionFit::Loop, MotionFit::Loop)
        } else {
            (MotionFit::WholeBody, MotionFit::Overlay)
        };
        let answer_var = |fit, variation| {
            self.database
                .answer(weapon, motion, fit, variation)
                .map_err(|error| {
                    let missing = self.database.missing_for_move(weapon, motion, variation);
                    miss(error, fetches(missing))
                })
        };
        let mut variation = cue.variation;
        let mut standing = answer_var(standing_fit, variation)?;
        // Long chant takes (e.g. `spell_chant-v3` 2.15s / `v4` 3.82s) require heavy
        // hurrying to peak inside a 0.8–1.1s cast window; prefer the tight base take
        // (`variation = 0`, 1.45s release) so chants peak on release at natural speed.
        if motion == MotionMove::Spell(df_anim::SpellMove::Chant)
            && standing.key_moment_s().is_some_and(|at_s| at_s > 1.8)
            && let Ok(shorter) = answer_var(standing_fit, 0)
        {
            variation = 0;
            standing = shorter;
        }
        let moving = answer_var(moving_fit, variation)?;
        // A move with no looping form of its own goes round whole until its stop.
        let action = |answer: &df_anim::MotionAnswer<'_>| {
            let action = answer
                .action()
                .ok_or(MotionMiss::Unplayable("not_an_action"))?;
            Ok(if cue.looped && !action.looped {
                action.looping()
            } else {
                action
            })
        };
        Ok(ResolvedCue {
            key: key.to_owned(),
            variation,
            kind: motion.kind(),
            release_ms: standing.key_moment_s().map(|at_s| f64::from(at_s) * 1000.0),
            length_ms: f64::from(standing.length_s) * 1000.0,
            standing: action(&standing)?,
            moving: action(&moving)?,
        })
    }
}

/// What `error` of the database means for the page, with the files `missing` for what was asked.
fn miss(error: AnimError, missing: Vec<MotionFetch>) -> MotionMiss {
    match error {
        AnimError::MotionNotLoaded { id, file } if missing.is_empty() => {
            MotionMiss::NotLoaded(vec![MotionFetch { id, file }])
        }
        AnimError::MotionNotLoaded { .. } => MotionMiss::NotLoaded(missing),
        AnimError::NotAnAction { .. } => MotionMiss::Unplayable("not_an_action"),
        _ => MotionMiss::Unplayable("no_motion"),
    }
}

/// The feed's time for a cued move: the figure's moment in the line and what it replaces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CueMoment {
    /// The figure's moment in the line: an actor's act starts then, a target's blow lands then.
    pub at_ms: f64,
    pub now_ms: f64,
    /// The figure's part in the line, when the page reads an act for it from the event.
    pub role: Option<Role>,
    /// The act the cue replaces and its variant: played in the cue's place by a figure the
    /// machine cannot drive.
    pub fallback: Option<(AnimState, u64)>,
    /// When the replaced act's effect leaves the figure, in milliseconds from its start.
    pub act_release_ms: Option<f64>,
}

/// How a cued move was fitted to the feed's time ([`fit_cue`]), for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CueFit {
    /// The pace it plays at: 1 is the move's own, and it is never slower.
    pub rate: f32,
    /// How long after the figure's moment it starts, in milliseconds (before it when negative:
    /// a defence starts ahead of the blow).
    pub start_ms: f64,
    /// How long after the feed's moment (the replaced act's release, or the blow) its key
    /// moment falls, in milliseconds; 0 when it meets it.
    pub late_ms: f64,
}

/// A cued move fitted to the feed's time, ready for a figure's machine.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineCue {
    pub id: u64,
    pub key: String,
    pub variation: u64,
    pub looped: bool,
    /// When it starts, on the play clock.
    pub at_ms: f64,
    /// When the act it replaces starts (the figure's moment): the table's clock for that act,
    /// so what reads it (a thrown weapon leaving the hand) keeps the feed's time.
    pub act_at_ms: f64,
    pub standing: MotionAction,
    pub moving: MotionAction,
    pub fallback: Option<(AnimState, u64)>,
    /// How long it plays at its pace (one round of a looping one).
    pub duration_ms: f64,
    pub fit: CueFit,
}

/// Earliest time the actor may begin a strike if a scripted defence has
/// to peak at contact. Leave one frame for the engine to sample the cue.
/// The rules and dice clocks remain independent of this presentation delay.
#[must_use]
pub fn after_defence_ms(
    start_ms: f64,
    actor_lead_ms: f64,
    defender_ready_ms: f64,
    cue: &MotionCueView,
) -> f64 {
    let Some(peak_ms) = cue.release_ms.filter(|ms| *ms > 0 && !cue.stop) else {
        return start_ms;
    };
    let peak = defender_ready_ms + f64::from(peak_ms) / HURRY_RATE + 1000. / 30.;
    start_ms.max(peak - actor_lead_ms)
}

/// Resolve a versatile item in the stance actually equipped. The host
/// describes the base class even when both palms are already on the grip.
/// Keep explicit clips, unarmed moves and alternate ranged cues intact.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn fit_grip_class(cue: &mut MotionCueView, equipped: WeaponClass) {
    if cue.clip.is_some()
        || !matches!(
            cue.motion.as_deref(),
            Some(
                "guard"
                    | "heavy"
                    | "parry"
                    | "strike_down"
                    | "strike_up"
                    | "strike_left_to_right"
                    | "strike_right_to_left"
                    | "thrust"
            )
        )
    {
        return;
    }
    if let Some(base) = cue.weapon_class.as_deref().and_then(WeaponClass::from_key)
        && base != equipped
        && crate::weapons::grip_class(base, true) == equipped
    {
        cue.weapon_class = Some(equipped.key().to_owned());
    }
}

/// Fits `resolved` (cue `cue`'s move) to `moment`. A move plays at its own pace. An actor's
/// move with a release starts late enough that the release falls where the replaced act's
/// does; when its release comes later than the act's it starts at once and is hurried, by no
/// more than [`HURRY_RATE`]. A short wind-up may use available time before the act.
/// Any remaining delay is logged as lateness. A target's move with a peak (a defence)
/// starts so the peak falls on the blow, hurried the same way when the blow is too near; this
/// is what the cue's `delay_ms` says, so the delay is not added again. Any other move starts
/// `delay_ms` after the figure's moment.
#[must_use]
pub fn fit_cue(cue: &MotionCueView, resolved: ResolvedCue, moment: &CueMoment) -> EngineCue {
    let delayed_ms = moment.at_ms + f64::from(cue.delay_ms);
    let release_ms = resolved.release_ms.filter(|release_ms| *release_ms > 0.0);
    let act_release_ms = moment.act_release_ms.filter(|act_ms| *act_ms > 0.0);
    // The pace that brings a key moment `release_ms` into the move down to `room_ms`.
    // Only `spell_chant` may use `CHANT_HURRY_RATE`; all other moves stay within `HURRY_RATE`.
    let max_hurry = if resolved.key == "spell_chant" {
        CHANT_HURRY_RATE
    } else {
        HURRY_RATE
    };
    let hurried =
        |release_ms: f64, room_ms: f64| (release_ms / room_ms.max(1.0)).clamp(1.0, max_hurry);
    let (at_ms, rate, late_ms) = match (moment.role, release_ms, act_release_ms) {
        (Some(Role::Actor), Some(release_ms), Some(act_ms)) => {
            let rate = hurried(release_ms, act_ms);
            let wait_ms = (act_ms - release_ms / rate).max(0.0);
            let late_ms = (release_ms / rate - act_ms).max(0.0);
            // Borrow a short wind-up from an available lead-in. Never start
            // before the feed, cut an explicit script delay, or displace the
            // attack's actual contact, die or projectile clocks.
            let early = if cue.delay_ms == 0 {
                late_ms.min((moment.at_ms - moment.now_ms).clamp(0.0, 600.0))
            } else {
                0.0
            };
            (delayed_ms + wait_ms - early, rate, late_ms - early)
        }
        (Some(Role::Target), Some(release_ms), _) => {
            let rate = hurried(release_ms, moment.at_ms - moment.now_ms);
            let at_ms = (moment.at_ms - release_ms / rate).max(moment.now_ms);
            let late_ms = (at_ms + release_ms / rate - moment.at_ms).max(0.0);
            (at_ms, rate, late_ms)
        }
        _ => (delayed_ms, 1.0, 0.0),
    };
    let pace = rate as f32;
    EngineCue {
        id: cue.id,
        key: resolved.key,
        variation: resolved.variation,
        looped: cue.looped,
        at_ms,
        act_at_ms: moment.at_ms,
        standing: resolved.standing.with_rate(pace),
        moving: resolved.moving.with_rate(pace),
        fallback: moment.fallback,
        duration_ms: resolved.length_ms / rate,
        fit: CueFit {
            rate: pace,
            start_ms: at_ms - moment.at_ms,
            late_ms,
        },
    }
}

/// What plays a cued move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionDriverKind {
    /// The motion machine.
    Engine,
    /// The fitted clip entering a physical fall or recovering from it.
    Ragdoll,
    /// The manifest's clips (the act the cue replaces), as before the engine.
    Clips,
}

/// A cued move starting or ending on a figure, for the log.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionLog {
    pub cue: u64,
    /// The move's key; `stop` for a stop cue.
    pub key: String,
    pub variation: u64,
    pub driver: MotionDriverKind,
    pub phase: VfxPhase,
    pub at_ms: f64,
    /// How long it is to play (`Start`) or played (`End`).
    pub duration_ms: f64,
    /// Why: `cued`, `looped` at a start; `finished`, `stopped`, `interrupted`, `down` at an end;
    /// for the clips, why the machine did not play it (`no_machine`, `not_loaded`, `refused`,
    /// `not_standing`, `fall`, or what the database said).
    pub why: String,
    /// How the machine's move was fitted to the feed's time, at its start.
    pub fit: Option<CueFit>,
}

impl MotionLog {
    /// Cue `cue` (move `key`, take `variation`) the machine does not play at `at_ms`, and
    /// `why`: the figure acts as before cues, or not at all when it has no model.
    #[must_use]
    pub fn clips(cue: u64, key: &str, variation: u64, at_ms: f64, why: &str) -> Self {
        Self {
            cue,
            key: key.to_owned(),
            variation,
            driver: MotionDriverKind::Clips,
            phase: VfxPhase::Start,
            at_ms,
            duration_ms: 0.0,
            why: why.to_owned(),
            fit: None,
        }
    }
}

/// The log entry of `figure`'s cued move: recipe `motion:<figure>:<move>`, part
/// `cue:<id>/take:<n>/driver:<engine|ragdoll|clips>/why:<why>`, and at a machine's start its fit:
/// `/rate:<pace>/start:<ms after the figure's moment>/late:<ms after the feed's moment>`.
#[must_use]
pub fn motion_entry(figure: &str, log: &MotionLog) -> VfxLogEntry {
    let driver = match log.driver {
        MotionDriverKind::Engine => "engine",
        MotionDriverKind::Ragdoll => "ragdoll",
        MotionDriverKind::Clips => "clips",
    };
    let fit = log.fit.map_or_else(String::new, |fit| {
        format!(
            "/rate:{:.2}/start:{}/late:{}",
            fit.rate,
            fit.start_ms.round() as i64,
            fit.late_ms.round() as i64
        )
    });
    VfxLogEntry {
        seq: 0,
        recipe: format!("motion:{figure}:{}", log.key),
        part: format!(
            "cue:{}/take:{}/driver:{driver}/why:{}{fit}",
            log.cue, log.variation, log.why
        ),
        phase: log.phase,
        at_ms: log.at_ms,
        duration_ms: log.duration_ms,
        hit: None,
        play_ms: None,
    }
}

/// The log entry of `figure` given its motion machine at `at_ms`, built for weapon class
/// `weapon`: recipe `motion:<figure>:engine`, part `class:<class|none>`.
#[must_use]
pub fn attach_entry(figure: &str, weapon: Option<WeaponClass>, at_ms: f64) -> VfxLogEntry {
    VfxLogEntry {
        seq: 0,
        recipe: format!("motion:{figure}:engine"),
        part: format!("class:{}", weapon.map_or("none", WeaponClass::key)),
        phase: VfxPhase::Start,
        at_ms,
        duration_ms: 0.0,
        hit: None,
        play_ms: None,
    }
}

/// The cue a machine is playing.
#[derive(Debug, Clone, PartialEq)]
struct Running {
    cue: u64,
    key: String,
    variation: u64,
    looped: bool,
    started_ms: f64,
    fit: CueFit,
}

impl Running {
    fn started(&self, duration_ms: f64) -> MotionLog {
        MotionLog {
            cue: self.cue,
            key: self.key.clone(),
            variation: self.variation,
            driver: MotionDriverKind::Engine,
            phase: VfxPhase::Start,
            at_ms: self.started_ms,
            duration_ms,
            why: if self.looped { "looped" } else { "cued" }.to_owned(),
            fit: Some(self.fit),
        }
    }

    fn ended(&self, now_ms: f64, why: &str) -> MotionLog {
        MotionLog {
            cue: self.cue,
            key: self.key.clone(),
            variation: self.variation,
            driver: MotionDriverKind::Engine,
            phase: VfxPhase::End,
            at_ms: now_ms,
            duration_ms: (now_ms - self.started_ms).max(0.0),
            why: why.to_owned(),
            fit: None,
        }
    }
}

/// What a frame asks of a figure's machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DriverFrame {
    pub now_ms: f64,
    pub elapsed_s: f32,
    /// The figure's ground speed on its path, in metres a second; 0 at a stand.
    pub speed_m_s: f32,
    /// Whether the figure is on its feet (not down, prone or dead, and not lying).
    pub standing: bool,
    /// Whether the manifest's clips are playing an act no cue replaced.
    pub clips_act: bool,
}

/// What the cues due this frame came to.
#[derive(Debug, Default)]
pub(crate) struct Begun {
    /// The acts replaced by cues the machine took, each with its variant and when it starts
    /// on the feed's time: the animator keeps their state and time.
    pub replaced: Vec<(AnimState, u64, f64)>,
    /// The acts of cues the machine refused, the same: the animator plays them itself.
    pub refused: Vec<(AnimState, u64, f64)>,
}

/// One figure's machine and the cues waiting on it (see the module).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EngineDriver {
    machine: MotionMachine,
    weapon: Option<WeaponClass>,
    /// How wide a square of the battlefield is, in metres: a figure's pace is told in squares.
    square_m: f32,
    /// The machine's last frame.
    pose: StandardPose,
    pub(crate) phases: df_anim::FootPhases,
    off_feet: bool,
    speed_m_s: f32,
    /// How much of the figure's pose is the machine's: 0 the manifest's clips, 1 the machine.
    share: f32,
    waiting: Vec<EngineCue>,
    /// When each waiting stop ends the looping move.
    stops: Vec<(u64, f64)>,
    running: Option<Running>,
    /// The cue the machine plays once the running one ends, and how long it is to play.
    next: Option<(Running, f64)>,
    /// The pose of the machine this one took the place of ([`EngineDriver::rearm`]), and how
    /// far the figure has eased out of it (0 to 1).
    leaving: Option<(StandardPose, f32)>,
}

impl EngineDriver {
    /// A driver standing in `machine`'s stance, built for weapon class `weapon`, on a
    /// battlefield whose squares are `square_m` wide.
    pub(crate) fn new(
        mut machine: MotionMachine,
        weapon: Option<WeaponClass>,
        square_m: f32,
    ) -> Self {
        let frame = machine.advance(0.0);
        Self {
            machine,
            weapon,
            square_m,
            pose: frame.pose,
            phases: frame.phases,
            off_feet: frame.off_feet,
            speed_m_s: 0.0,
            share: 0.0,
            waiting: Vec::new(),
            stops: Vec::new(),
            running: None,
            next: None,
            leaving: None,
        }
    }

    /// Gives the figure `machine`, built for weapon class `weapon`, in place of the one it
    /// has: the weapon in its hand changed. The cues and stops waiting stay, the machine's
    /// share of the pose stays, and the figure eases from the old stance into the new one
    /// over the hand-over time, never through the manifest's clips: the pose is the old
    /// stance's until the next [`EngineDriver::advance`]. Call it only while no cued move
    /// plays ([`EngineDriver::mid_move`]): a playing move would be cut.
    pub(crate) fn rearm(&mut self, machine: MotionMachine, weapon: Option<WeaponClass>) {
        self.leaving = Some((self.pose.clone(), 0.0));
        self.machine = machine;
        self.weapon = weapon;
    }

    /// Whether a cued move plays now or follows the one playing.
    pub(crate) fn mid_move(&self) -> bool {
        self.running.is_some() || self.next.is_some()
    }

    pub(crate) fn weapon(&self) -> Option<WeaponClass> {
        self.weapon
    }

    pub(crate) fn square_m(&self) -> f32 {
        self.square_m
    }

    /// Whether a cued move plays or waits: the machine is not to be replaced now.
    pub(crate) fn busy(&self) -> bool {
        self.running.is_some() || self.next.is_some() || !self.waiting.is_empty()
    }

    /// Whether a finite (non-looped) cued move is playing or queued.
    pub(crate) fn playing_one_shot(&self) -> bool {
        self.running.as_ref().is_some_and(|r| !r.looped)
            || self.next.as_ref().is_some_and(|(n, _)| !n.looped)
            || self.waiting.iter().any(|c| !c.looped)
    }

    /// An idle machine arriving at a frozen checkpoint would otherwise
    /// remain at zero weight until the first turn advances the play clock.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn settle_initial_guard(&mut self) {
        if !self.busy() && self.leaving.is_none() && self.share == 0.0 {
            self.share = 1.0;
        }
    }

    pub(crate) fn share(&self) -> f32 {
        self.share
    }

    pub(crate) fn pose(&self) -> &StandardPose {
        &self.pose
    }

    pub(crate) fn off_feet(&self) -> bool {
        self.off_feet
    }

    /// The key of the cued move playing now.
    pub(crate) fn playing(&self) -> Option<&str> {
        self.running.as_ref().map(|running| running.key.as_str())
    }

    pub(crate) fn move_elapsed_s(&self, now_ms: f64) -> f32 {
        self.running
            .as_ref()
            .map_or(0., |cue| ((now_ms - cue.started_ms).max(0.) * 0.001) as f32)
    }

    pub(crate) fn speed_m_s(&self) -> f32 {
        self.speed_m_s
    }

    /// A short recorded loose may begin well after the feed starts its draw.
    /// Expose that lead for aiming without consuming the cue or changing its clock.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn waiting_draw(&self, now_ms: f64) -> Option<(u64, f64)> {
        self.waiting
            .iter()
            .filter_map(|cue| {
                let (AnimState::Ranged, seq) = cue.fallback? else {
                    return None;
                };
                (matches!(cue.key.as_str(), "loose" | "bow_shot")
                    && (cue.act_at_ms..cue.at_ms).contains(&now_ms))
                .then_some((seq, cue.act_at_ms))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub(crate) fn cue(&mut self, cue: EngineCue) {
        self.waiting.push(cue);
    }

    /// Ends the looping move at `at_ms` (stop cue `cue`).
    pub(crate) fn stop(&mut self, cue: u64, at_ms: f64) {
        self.stops.push((cue, at_ms));
    }

    /// Starts the cues due at `frame`, and ends a looping move whose stop is due.
    pub(crate) fn begin_due(&mut self, frame: &DriverFrame, log: &mut Vec<MotionLog>) -> Begun {
        let now_ms = frame.now_ms;
        let mut begun = Begun::default();
        let mut due = Vec::new();
        self.waiting.retain(|cue| {
            let ready = cue.at_ms <= now_ms;
            if ready {
                due.push(cue.clone());
            }
            !ready
        });
        for cue in due {
            let clips = |why: &str| MotionLog::clips(cue.id, &cue.key, cue.variation, now_ms, why);
            let act = cue
                .fallback
                .map(|(state, variant)| (state, variant, cue.act_at_ms));
            if !frame.standing {
                // A figure on the floor acts nothing, cued or not.
                log.push(clips("not_standing"));
                continue;
            }
            let action = if self.machine.asked_to_travel() {
                cue.moving.clone()
            } else {
                cue.standing.clone()
            };
            let outcome = self.machine.act(action);
            if outcome == ActOutcome::Refused {
                log.push(clips("refused"));
                begun.refused.extend(act);
                continue;
            }
            begun.replaced.extend(act);
            let running = Running {
                cue: cue.id,
                key: cue.key,
                variation: cue.variation,
                looped: cue.looped,
                started_ms: now_ms,
                fit: cue.fit,
            };
            if outcome == ActOutcome::Queued {
                // It waits for the playing move's blow: its start is logged when it starts.
                self.next = Some((running, cue.duration_ms));
                continue;
            }
            if let Some(cut) = self.running.take() {
                log.push(cut.ended(now_ms, "interrupted"));
            }
            log.push(running.started(cue.duration_ms));
            self.running = Some(running);
        }
        let mut stopped = false;
        self.stops.retain(|&(_, at_ms)| {
            stopped |= at_ms <= now_ms;
            at_ms > now_ms
        });
        if stopped {
            self.machine.release_hold();
            if let Some(looping) = self.running.take_if(|running| running.looped) {
                log.push(looping.ended(now_ms, "stopped"));
            }
        }
        begun
    }

    /// Moves the machine on by `frame` and settles how much of the pose is its own.
    pub(crate) fn advance(&mut self, frame: &DriverFrame, log: &mut Vec<MotionLog>) {
        let step_s = frame.elapsed_s.clamp(0.0, LONGEST_STEP_S);
        self.machine.set_speed(frame.speed_m_s);
        let moved = self.machine.advance(step_s);
        for event in &moved.events {
            match event {
                MotionEvent::ActionEnded { id } => {
                    if let Some(ended) = self.running.take_if(|running| running.key == *id) {
                        log.push(ended.ended(frame.now_ms, "finished"));
                    }
                }
                MotionEvent::ActionStarted { id, .. } => {
                    if let Some((mut waited, duration_ms)) =
                        self.next.take_if(|(waited, _)| waited.key == *id)
                    {
                        waited.started_ms = frame.now_ms;
                        log.push(waited.started(duration_ms));
                        self.running = Some(waited);
                    }
                }
                MotionEvent::Travel { .. } | MotionEvent::ActionReleased { .. } => {}
            }
        }
        let step = step_s * 1000.0 / HANDOVER_MS;
        self.leaving = self
            .leaving
            .take()
            .map(|(left, along)| (left, along + step))
            .filter(|(_, along)| *along < 1.0);
        self.pose = match &self.leaving {
            // Smoothstep out of the stance of the machine this one replaced.
            Some((left, along)) => left.blend(&moved.pose, along * along * (3.0 - 2.0 * along)),
            None => moved.pose,
        };
        self.phases = moved.phases;
        self.off_feet = moved.off_feet;
        self.speed_m_s = moved.speed_m_s;
        if !frame.standing
            && let Some(fallen) = self.running.take()
        {
            // The fall is the page's own (a ragdoll, a held floor pose): the move gives way.
            self.machine.release_hold();
            self.next = None;
            log.push(fallen.ended(frame.now_ms, "down"));
        }
        let drives = frame.standing && (self.running.is_some() || !frame.clips_act);
        self.share = if drives {
            (self.share + step).min(1.0)
        } else {
            (self.share - step).max(0.0)
        };
    }
}
