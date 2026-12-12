//! Battle replays (development): every battle is recorded as it is played, and its timeline can be
//! moved through while the host runs (owner request, 2026-12-08: record the moves and go forward
//! and back through the game at runtime).
//!
//! A recording holds the battle's seed, level, scene, party and script revision, every tick's
//! trace (its dice, the decisions `tactics.choose` made and the feed events it added) and a
//! checkpoint of the whole battle at every turn start. It is written as it grows to
//! `<replays>/<id>.jsonl`: one [`ReplayLine`] per line, the header first.
//!
//! Seeking restores the nearest checkpoint at or before the target and re-simulates the recorded
//! steps up to it, handing each tick its recorded dice; the decisions are made again by the
//! scripts and checked. The first step whose decisions, dice, events or error differ from the
//! recording stops the re-simulation and is reported (a script changed since, say). A file on disk
//! is never changed after it is written: resuming live play from an earlier point, or past the end
//! of a loaded replay, starts a new replay that branches from it.
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use df_battle_script::{BattleCheckpoint, BattleError, BattleRuntime, TickTrace};
use df_battlefield::timeline::{
    DivergenceView, ReplayEntry, ReplayList, SeekTarget, TimelineMode, TimelineStep, TimelineView,
};

use crate::hand;
use crate::limits::{
    MAXIMUM_DIVERGENCE_TEXT_CHARS, MAXIMUM_LISTED_REPLAYS, MAXIMUM_REPLAY_FILE_BYTES,
    MAXIMUM_REPLAY_ID_CHARS, MAXIMUM_TICKS_PER_TURN,
};
use crate::narration::NarratedLine;

/// The replay file format's version, in every header.
pub const REPLAY_FORMAT_VERSION: u32 = 1;
/// A replay file's extension.
const REPLAY_EXTENSION: &str = "jsonl";
/// The `battle.state` phase of a battle that is over.
const ENDED_PHASE: &str = "ended";
/// The resource holding the battle's phase.
const STATE_RESOURCE: &str = "battle.state";

/// Tells replays started in the same millisecond apart.
static NEXT_REPLAY: AtomicU32 = AtomicU32::new(1);

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Why a replay call failed.
#[derive(Debug)]
pub enum ReplayError {
    Runtime(BattleError),
    /// The replay id is not letters, digits, `-` and `_`, or is too long.
    InvalidId,
    /// No saved replay has this id.
    Unknown(String),
    /// The file is larger than the host reads back.
    TooLarge(String),
    /// The file is not a replay this host reads.
    Unreadable {
        id: String,
        reason: String,
    },
    /// The replay was recorded on another level.
    OtherLevel {
        id: String,
        level: String,
    },
    /// Input for the live battle came while the battle shows an earlier point of its recording.
    NotLive,
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(error) => write!(formatter, "{error}"),
            Self::InvalidId => formatter.write_str("the replay id is not valid"),
            Self::Unknown(id) => write!(formatter, "there is no replay {id}"),
            Self::TooLarge(id) => write!(formatter, "the replay {id} is too large to read"),
            Self::Unreadable { id, reason } => write!(formatter, "the replay {id}: {reason}"),
            Self::OtherLevel { id, level } => {
                write!(formatter, "the replay {id} was recorded on level {level}")
            }
            Self::NotLive => {
                formatter.write_str("the battle shows an earlier point of its recording")
            }
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<BattleError> for ReplayError {
    fn from(error: BattleError) -> Self {
        Self::Runtime(error)
    }
}

/// The round and active combatant of `battle.turn`; a change of either starts a turn.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TurnMark {
    pub round: u32,
    pub active: Option<String>,
}

impl TurnMark {
    fn of(turn: Option<&serde_json::Value>) -> Self {
        let field = |name: &str| turn.and_then(|turn| turn.get(name));
        Self {
            round: field("round")
                .and_then(serde_json::Value::as_u64)
                .and_then(|round| u32::try_from(round).ok())
                .unwrap_or(0),
            active: field("active")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        }
    }
}

/// What a recording is of: its first line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayHeader {
    pub version: u32,
    pub id: String,
    pub level: String,
    pub scene: String,
    pub seed: u64,
    /// The encounter preset the battle started with, if the host chose one.
    #[serde(default)]
    pub preset: Option<String>,
    /// The hero sheets the battle started with.
    pub party: Vec<serde_json::Value>,
    /// [`BattleRuntime::script_revision`] when the recording began.
    pub script_revision: String,
    pub recorded_at_ms: u64,
    /// The turn at step 0.
    pub opening: TurnMark,
    /// The replay this one branched from, and the last step they share.
    pub parent: Option<ReplayParent>,
}

/// Where a branch left its parent replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayParent {
    pub id: String,
    pub step: u32,
}

/// A value the host wrote into the battle just before a tick: a phone's claim or choice
/// (`scripts/hand.lua`). Re-simulating the step writes it again first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceWrite {
    pub resource: String,
    pub value: serde_json::Value,
}

/// One recorded tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedStep {
    pub step: u32,
    /// Written into the battle before the tick, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<ResourceWrite>,
    /// The turn after the tick.
    pub turn: TurnMark,
    /// Whose decision the tick played, else whose turn it was.
    pub actor: Option<String>,
    /// The tick began a new turn; a checkpoint follows it.
    pub turn_start: bool,
    pub trace: TickTrace,
}

/// One line of a replay file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "snake_case")]
pub enum ReplayLine {
    Header(ReplayHeader),
    Step(RecordedStep),
    /// The battle after `step`.
    Checkpoint {
        step: u32,
        checkpoint: BattleCheckpoint,
    },
    /// The scripts had changed (and were reloaded) when `step` was checkpointed.
    Revision {
        step: u32,
        script_revision: String,
    },
    /// The DM's line narrating `step` (`crate::narration`): its text, voice and clip.
    Narration {
        step: u32,
        narration: NarratedLine,
    },
}

/// Maximum recorded steps retained in memory per [`Recording`].
pub const MAX_RECORDED_STEPS: usize = 4_096;
/// Maximum checkpoints retained in memory per [`Recording`] (step 0 is always retained).
pub const MAX_RECORDED_CHECKPOINTS: usize = 256;

/// A whole recording in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub header: ReplayHeader,
    pub steps: Vec<RecordedStep>,
    pub checkpoints: BTreeMap<u32, BattleCheckpoint>,
    /// Revision changes after the header's, by the step they were noticed at.
    pub revisions: BTreeMap<u32, String>,
    /// The DM's lines, by the step each narrates.
    pub narrations: BTreeMap<u32, NarratedLine>,
}

impl Recording {
    /// The last recorded step.
    pub fn end(&self) -> u32 {
        self.steps.last().map_or(0, |step| step.step)
    }

    /// Looks up retained step `step` (from 1), returning `None` if not retained.
    pub(crate) fn find_step(&self, step: u32) -> Option<&RecordedStep> {
        let first = self.steps.first()?.step;
        let index = usize::try_from(step.checked_sub(first)?).ok()?;
        self.steps.get(index).filter(|entry| entry.step == step)
    }

    /// Appends `recorded` while keeping [`Self::steps`] bounded at [`MAX_RECORDED_STEPS`],
    /// evicting oldest entries when over capacity.
    pub(crate) fn push_step(&mut self, recorded: RecordedStep) {
        self.steps.push(recorded);
        if self.steps.len() > MAX_RECORDED_STEPS {
            let drop_count = self.steps.len() - MAX_RECORDED_STEPS;
            self.steps.drain(..drop_count);
            if let Some(oldest) = self.steps.first().map(|step| step.step) {
                self.narrations.retain(|&step, _| step >= oldest);
                let carry = self
                    .revisions
                    .range(..oldest)
                    .next_back()
                    .map(|(&step, rev)| (step, rev.clone()));
                self.revisions.retain(|&step, _| step >= oldest);
                if let Some((step, rev)) = carry {
                    self.revisions.insert(step, rev);
                }
            }
        }
    }

    /// Inserts `checkpoint` at `step` while keeping [`Self::checkpoints`] bounded at
    /// [`MAX_RECORDED_CHECKPOINTS`], always preserving step 0.
    pub(crate) fn insert_checkpoint(&mut self, step: u32, checkpoint: BattleCheckpoint) {
        self.checkpoints.insert(step, checkpoint);
        while self.checkpoints.len() > MAX_RECORDED_CHECKPOINTS {
            let Some(&evict) = self.checkpoints.keys().find(|&&key| key > 0) else {
                break;
            };
            self.checkpoints.remove(&evict);
        }
    }

    fn mark_at(&self, position: u32) -> &TurnMark {
        match position {
            0 => &self.header.opening,
            step => self
                .find_step(step)
                .map_or(&self.header.opening, |entry| &entry.turn),
        }
    }

    fn turns(&self) -> usize {
        self.steps.iter().filter(|step| step.turn_start).count()
    }

    /// The recording as its file's lines, in order.
    fn lines(&self) -> Vec<ReplayLine> {
        let mut lines = vec![ReplayLine::Header(self.header.clone())];
        if let Some(checkpoint) = self.checkpoints.get(&0) {
            lines.push(ReplayLine::Checkpoint {
                step: 0,
                checkpoint: checkpoint.clone(),
            });
        }
        for step in &self.steps {
            lines.push(ReplayLine::Step(step.clone()));
            if let Some(revision) = self.revisions.get(&step.step) {
                lines.push(ReplayLine::Revision {
                    step: step.step,
                    script_revision: revision.clone(),
                });
            }
            if let Some(narration) = self.narrations.get(&step.step) {
                lines.push(ReplayLine::Narration {
                    step: step.step,
                    narration: narration.clone(),
                });
            }
            if let Some(checkpoint) = self.checkpoints.get(&step.step) {
                lines.push(ReplayLine::Checkpoint {
                    step: step.step,
                    checkpoint: checkpoint.clone(),
                });
            }
        }
        lines
    }

    /// The newest script revision recorded.
    fn revision(&self) -> &str {
        self.revisions
            .values()
            .next_back()
            .unwrap_or(&self.header.script_revision)
    }
}

/// What a new recording is of, and where its files go.
#[derive(Debug, Clone)]
pub struct ReplaySource {
    pub level: String,
    pub scene: String,
    pub seed: u64,
    pub preset: Option<String>,
    pub party: Vec<serde_json::Value>,
    /// Where replay files are written.
    pub directory: PathBuf,
}

/// An open replay file, written a line at a time.
struct ReplayFile {
    writer: BufWriter<File>,
    bytes: u64,
}

impl ReplayFile {
    fn create(directory: &Path, id: &str) -> std::io::Result<Self> {
        std::fs::create_dir_all(directory)?;
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(replay_path(directory, id))?;
        Ok(Self {
            writer: BufWriter::new(file),
            bytes: 0,
        })
    }

    /// Writes and flushes one line; returns its length in bytes.
    fn write(&mut self, line: &ReplayLine) -> std::io::Result<u64> {
        let mut text = serde_json::to_vec(line)?;
        text.push(b'\n');
        self.writer.write_all(&text)?;
        self.writer.flush()?;
        let length = u64::try_from(text.len()).unwrap_or(u64::MAX);
        self.bytes += length;
        Ok(length)
    }
}

/// Where the shown battle departed from its recording.
struct Divergence {
    view: DivergenceView,
    /// The re-simulated tick, kept so live play can go on from it.
    trace: TickTrace,
    /// What was written before it.
    writes: Vec<ResourceWrite>,
}

/// How one paced tick moved the timeline.
#[derive(Debug, PartialEq, Eq, Default)]
pub struct Advance {
    /// The script error of the tick played, if one stopped it.
    pub error: Option<String>,
    /// The tick re-simulated a recorded step and it differed from the recording.
    pub diverged: bool,
    /// Whether the tick actually mutated or stepped the battle state.
    pub changed: bool,
    /// Whether the battle is now in `phase == "ended"`.
    pub ended: bool,
}

/// A battle's recording and the point of it the runtime shows.
pub struct Timeline {
    recording: Recording,
    /// Absent for a loaded replay (its file is never changed) and after a write failed.
    file: Option<ReplayFile>,
    /// Live play from here first branches into a new replay with its own file.
    branch_before_live: bool,
    source: ReplaySource,
    position: u32,
    divergence: Option<Divergence>,
    /// The scripts' revision when it was last looked at.
    current_revision: String,
    problem: Option<String>,
}

impl Timeline {
    /// Starts recording the battle `runtime` has just started (or reset): step 0 is now.
    pub fn begin(runtime: &BattleRuntime, source: ReplaySource) -> Result<Self, ReplayError> {
        let checkpoint = runtime.checkpoint()?;
        let opening = TurnMark::of(runtime.snapshot()?.turn.as_ref());
        let revision = runtime.script_revision()?;
        let header = ReplayHeader {
            version: REPLAY_FORMAT_VERSION,
            id: new_replay_id(&source.level),
            level: source.level.clone(),
            scene: source.scene.clone(),
            seed: source.seed,
            preset: source.preset.clone(),
            party: source.party.clone(),
            script_revision: revision.clone(),
            recorded_at_ms: now_ms(),
            opening,
            parent: None,
        };
        let recording = Recording {
            header,
            steps: Vec::new(),
            checkpoints: BTreeMap::from([(0, checkpoint)]),
            revisions: BTreeMap::new(),
            narrations: BTreeMap::new(),
        };
        let mut timeline = Self {
            recording,
            file: None,
            branch_before_live: false,
            source,
            position: 0,
            divergence: None,
            current_revision: revision,
            problem: None,
        };
        timeline.open_file();
        Ok(timeline)
    }

    /// Shows a loaded `recording` from its step 0 on `runtime`, started on its level, seed and
    /// party.
    pub fn open(
        runtime: &BattleRuntime,
        recording: Recording,
        source: ReplaySource,
    ) -> Result<Self, ReplayError> {
        let opening = recording
            .checkpoints
            .get(&0)
            .ok_or_else(|| ReplayError::Unreadable {
                id: recording.header.id.clone(),
                reason: "it has no checkpoint at step 0".to_owned(),
            })?;
        runtime.restore(opening)?;
        let current_revision = runtime.script_revision()?;
        Ok(Self {
            recording,
            file: None,
            branch_before_live: true,
            source,
            position: 0,
            divergence: None,
            current_revision,
            problem: None,
        })
    }

    pub fn id(&self) -> &str {
        &self.recording.header.id
    }

    pub fn recording(&self) -> &Recording {
        &self.recording
    }

    /// The step shown.
    pub fn position(&self) -> u32 {
        self.position
    }

    /// A re-simulated step differed from the recording and the battle shows the new outcome.
    pub fn diverged(&self) -> bool {
        self.divergence.is_some()
    }

    /// Records `narration` as the DM's line of the step shown now, when the battle is live
    /// there; `false` when it is not (reviewing, diverged), and nothing is recorded.
    pub fn record_narration(&mut self, narration: NarratedLine) -> bool {
        if !self.is_live() || self.position == 0 {
            return false;
        }
        let step = self.position;
        self.write(&ReplayLine::Narration {
            step,
            narration: narration.clone(),
        });
        self.recording.narrations.insert(step, narration);
        true
    }

    /// The battle shows the end of its recording and plays on live from there.
    pub fn is_live(&self) -> bool {
        self.position == self.recording.end() && self.divergence.is_none()
    }

    /// One paced tick: the next recorded step while reviewing, else a live tick recorded.
    /// Nothing while diverged.
    pub fn advance(&mut self, runtime: &BattleRuntime) -> Result<Advance, ReplayError> {
        if self.divergence.is_some() {
            return Ok(Advance::default());
        }
        if self.position < self.recording.end() {
            let step = self.position + 1;
            let matched = self.resimulate(runtime, step)?;
            let Some(played) = self.recording.find_step(step) else {
                return Err(ReplayError::Unreadable {
                    id: self.id().to_owned(),
                    reason: format!("step {step} is no longer retained"),
                });
            };
            if matched {
                record(format!(
                    "BATTLE replay step id={} at={step} end={} actor={} events={}",
                    self.id(),
                    self.recording.end(),
                    played.actor.as_deref().unwrap_or("none"),
                    played.trace.events.len()
                ));
            }
            return Ok(Advance {
                error: played.trace.error.clone(),
                diverged: !matched,
                changed: true,
                ended: false,
            });
        }
        if hand::holds(runtime)? {
            return Ok(Advance::default());
        }
        let played = self.play_live(runtime, Vec::new())?;
        let ended = battle_ended(runtime)?;
        Ok(Advance {
            error: played.and_then(|step| {
                self.recording
                    .find_step(step)
                    .and_then(|entry| entry.trace.error.clone())
            }),
            diverged: false,
            changed: played.is_some(),
            ended,
        })
    }

    /// One whole turn on: to the next turn start while reviewing; live, ticks until the next turn
    /// starts or the battle ends.
    pub fn step_turn(&mut self, runtime: &BattleRuntime) -> Result<(), ReplayError> {
        if !self.is_live() {
            return self.seek(runtime, SeekTarget::Turns(1)).map(|_| ());
        }
        for _ in 0..MAXIMUM_TICKS_PER_TURN {
            if hand::holds(runtime)? {
                return Ok(());
            }
            let Some(step) = self.play_live(runtime, Vec::new())? else {
                return Ok(());
            };
            let Some(played) = self.recording.find_step(step) else {
                return Ok(());
            };
            if let Some(message) = &played.trace.error {
                return Err(BattleError::Script {
                    message: message.clone(),
                }
                .into());
            }
            if played.turn_start || played.trace.phase.as_deref() == Some(ENDED_PHASE) {
                return Ok(());
            }
        }
        Err(BattleError::TurnDidNotEnd {
            ticks: MAXIMUM_TICKS_PER_TURN,
        }
        .into())
    }

    /// Moves the battle to `target`, re-simulating every step from the position (forward) or from
    /// the nearest checkpoint before the target (back); returns the step reached (short of the
    /// target when a step diverged).
    pub fn seek(
        &mut self,
        runtime: &BattleRuntime,
        target: SeekTarget,
    ) -> Result<u32, ReplayError> {
        let started = Instant::now();
        let from = self.position;
        let goal = self.target_step(target);
        let nearest = self
            .recording
            .checkpoints
            .range(..=goal)
            .next_back()
            .map_or(0, |(step, _)| *step);
        // Forward from a matching point every step is played again, so it is checked; back, or
        // away from a divergence, the nearest checkpoint is the start.
        let onward_from_here = self.divergence.is_none() && goal >= self.position;
        let mut restored = None;
        if !onward_from_here {
            let checkpoint = self.recording.checkpoints.get(&nearest).ok_or_else(|| {
                ReplayError::Unreadable {
                    id: self.id().to_owned(),
                    reason: "it has no checkpoint at step 0".to_owned(),
                }
            })?;
            runtime.restore(checkpoint)?;
            self.position = nearest;
            self.divergence = None;
            restored = Some(nearest);
        }
        let mut resimulated = 0;
        while self.position < goal {
            resimulated += 1;
            if !self.resimulate(runtime, self.position + 1)? {
                break;
            }
        }
        record(format!(
            "BATTLE replay seek id={} target={} from={from} to={} restored={} \
resimulated={resimulated} diverged={} ms={}",
            self.id(),
            target.query(),
            self.position,
            restored.map_or_else(|| "none".to_owned(), |step| step.to_string()),
            self.divergence.is_some(),
            started.elapsed().as_millis()
        ));
        Ok(self.position)
    }

    /// Live play goes on from the point shown, in a new replay branching from this one (the
    /// recording before it is copied; the old file stays). From a divergence, the re-simulated
    /// step is the branch's first new step. Nothing when already live.
    pub fn resume(&mut self, runtime: &BattleRuntime) -> Result<(), ReplayError> {
        if self.is_live() && !self.branch_before_live {
            return Ok(());
        }
        let diverged = self.divergence.take();
        let shared = match &diverged {
            Some(divergence) => divergence.view.step - 1,
            None => self.position,
        };
        self.branch(shared);
        if let Some(divergence) = diverged {
            self.append(runtime, divergence.trace, divergence.writes)?;
        }
        Ok(())
    }

    /// The timeline as the page draws it.
    pub fn view(&self, playing: bool, tick_ms: u32) -> TimelineView {
        let mode = match (&self.divergence, self.is_live()) {
            (Some(_), _) => TimelineMode::Diverged,
            (None, true) => TimelineMode::Live,
            (None, false) => TimelineMode::Review,
        };
        TimelineView {
            replay: self.id().to_owned(),
            parent: self
                .recording
                .header
                .parent
                .as_ref()
                .map(|parent| parent.id.clone()),
            level: self.recording.header.level.clone(),
            mode,
            position: self.position,
            end: self.recording.end(),
            playing,
            tick_ms,
            steps: self
                .recording
                .steps
                .iter()
                .map(|step| TimelineStep {
                    step: step.step,
                    round: step.turn.round,
                    actor: step.actor.clone(),
                    turn_start: step.turn_start,
                    first_event: step.trace.events.first().map(|event| event.seq),
                    events: u32::try_from(step.trace.events.len()).unwrap_or(u32::MAX),
                })
                .collect(),
            divergence: self
                .divergence
                .as_ref()
                .map(|divergence| divergence.view.clone()),
            scripts_changed: self.scripts_changed(),
            problem: self.problem.clone(),
        }
    }

    /// The scripts differ from the ones the recording was last made with.
    pub fn scripts_changed(&self) -> bool {
        self.recording.revision() != self.current_revision
    }

    fn target_step(&self, target: SeekTarget) -> u32 {
        let end = self.recording.end();
        match target {
            SeekTarget::Step(step) => step.min(end),
            SeekTarget::End => end,
            SeekTarget::Steps(count) => {
                let moved = i64::from(self.position) + i64::from(count);
                u32::try_from(moved.clamp(0, i64::from(end))).unwrap_or(0)
            }
            SeekTarget::Event(seq) => self
                .recording
                .steps
                .iter()
                .find(|step| step.trace.events.iter().any(|event| event.seq >= seq))
                .map_or(end, |step| step.step),
            SeekTarget::Turns(count) => self.turn_start_from(count),
        }
    }

    /// The turn start `count` turns from the position: on (positive) or back (negative; the
    /// first one back is the start of the turn shown, unless it starts here).
    fn turn_start_from(&self, count: i32) -> u32 {
        let starts: Vec<u32> = std::iter::once(0)
            .chain(
                self.recording
                    .steps
                    .iter()
                    .filter(|step| step.turn_start)
                    .map(|step| step.step),
            )
            .collect();
        let skipped = usize::try_from(count.unsigned_abs())
            .unwrap_or(usize::MAX)
            .saturating_sub(1);
        if count >= 0 {
            starts
                .iter()
                .filter(|step| **step > self.position)
                .nth(skipped)
                .copied()
                .unwrap_or(self.recording.end())
        } else {
            starts
                .iter()
                .rev()
                .filter(|step| **step < self.position)
                .nth(skipped)
                .copied()
                .unwrap_or(0)
        }
    }

    /// Plays recorded `step` again (the battle is at the step before it) and checks it; false
    /// when it differed, which is then the divergence shown.
    fn resimulate(&mut self, runtime: &BattleRuntime, step: u32) -> Result<bool, ReplayError> {
        let Some(recorded) = self.recording.find_step(step) else {
            return Err(ReplayError::Unreadable {
                id: self.id().to_owned(),
                reason: format!("step {step} is no longer retained"),
            });
        };
        for write in &recorded.writes {
            runtime.set_resource(&write.resource, write.value.clone())?;
        }
        let trace = runtime.traced_tick(recorded.trace.rolls.clone())?;
        let difference = first_difference(step, &recorded.trace, &trace);
        self.position = step;
        let Some(view) = difference else {
            return Ok(true);
        };
        record(format!(
            "BATTLE replay diverged id={} step={step} what={:?} expected={:?} found={:?} \
scripts_changed={}",
            self.id(),
            view.what,
            view.expected,
            view.found,
            self.scripts_changed()
        ));
        let writes = self
            .recording
            .find_step(step)
            .map_or_else(Vec::new, |entry| entry.writes.clone());
        self.divergence = Some(Divergence {
            view,
            trace,
            writes,
        });
        Ok(false)
    }

    /// Writes `writes` into the live battle and plays one tick, both recorded as the next step; the
    /// new step, or `None` when the battle has ended (the writes are then not made).
    pub fn play_input(
        &mut self,
        runtime: &BattleRuntime,
        writes: Vec<ResourceWrite>,
    ) -> Result<Option<u32>, ReplayError> {
        if !self.is_live() {
            return Err(ReplayError::NotLive);
        }
        self.play_live(runtime, writes)
    }

    /// A live tick after `writes`, recorded; the new step, or `None` when the battle has ended.
    fn play_live(
        &mut self,
        runtime: &BattleRuntime,
        writes: Vec<ResourceWrite>,
    ) -> Result<Option<u32>, ReplayError> {
        if self.branch_before_live {
            self.branch(self.position);
        }
        if !writes.is_empty() && battle_ended(runtime)? {
            return Ok(None);
        }
        for write in &writes {
            runtime.set_resource(&write.resource, write.value.clone())?;
        }
        let trace = runtime.traced_tick(Vec::new())?;
        if !trace.ran {
            return Ok(None);
        }
        self.append(runtime, trace, writes).map(Some)
    }

    /// Records `trace` (played after `writes`) as the next step, and a checkpoint after it when it
    /// began a turn.
    fn append(
        &mut self,
        runtime: &BattleRuntime,
        trace: TickTrace,
        writes: Vec<ResourceWrite>,
    ) -> Result<u32, ReplayError> {
        let step = self.recording.end() + 1;
        let previous = self.recording.mark_at(step - 1).clone();
        let turn = TurnMark::of(trace.turn.as_ref());
        let turn_start = turn != previous;
        let actor = trace
            .decisions
            .first()
            .map(|decision| decision.combatant.clone())
            .or(previous.active);
        let recorded = RecordedStep {
            step,
            writes,
            turn,
            actor,
            turn_start,
            trace,
        };
        self.write(&ReplayLine::Step(recorded.clone()));
        self.recording.push_step(recorded);
        self.position = step;
        if turn_start {
            self.checkpoint(runtime, step)?;
        }
        Ok(step)
    }

    fn checkpoint(&mut self, runtime: &BattleRuntime, step: u32) -> Result<(), ReplayError> {
        let started = Instant::now();
        let checkpoint = runtime.checkpoint()?;
        let revision = runtime.script_revision()?;
        if revision != self.recording.revision() {
            self.write(&ReplayLine::Revision {
                step,
                script_revision: revision.clone(),
            });
            self.recording.revisions.insert(step, revision.clone());
        }
        self.current_revision = revision;
        let written = self.write(&ReplayLine::Checkpoint {
            step,
            checkpoint: checkpoint.clone(),
        });
        self.recording.insert_checkpoint(step, checkpoint);
        record(format!(
            "BATTLE replay saved id={} step={step} round={} turns={} checkpoint_bytes={} \
file_bytes={} ms={}",
            self.id(),
            self.recording.mark_at(step).round,
            self.recording.turns(),
            written.unwrap_or(0),
            self.file.as_ref().map_or(0, |file| file.bytes),
            started.elapsed().as_millis()
        ));
        Ok(())
    }

    /// Makes this a new replay holding the steps up to `shared` of the old one, with its own file.
    /// The battle must be at `shared`.
    fn branch(&mut self, shared: u32) {
        let parent = ReplayParent {
            id: self.id().to_owned(),
            step: shared,
        };
        let header = &mut self.recording.header;
        header.parent = Some(parent.clone());
        header.id = new_replay_id(&header.level);
        header.recorded_at_ms = now_ms();
        self.recording.steps.retain(|entry| entry.step <= shared);
        self.recording.checkpoints.retain(|step, _| *step <= shared);
        self.recording.revisions.retain(|step, _| *step <= shared);
        self.recording.narrations.retain(|step, _| *step <= shared);
        self.position = shared;
        self.divergence = None;
        self.branch_before_live = false;
        self.problem = None;
        record(format!(
            "BATTLE replay resume id={} parent={} at={shared}",
            self.id(),
            parent.id,
        ));
        self.open_file();
    }

    /// Creates the replay's file and writes the recording so far into it.
    fn open_file(&mut self) {
        let directory = self.source.directory.clone();
        let opened = ReplayFile::create(&directory, self.id()).and_then(|mut file| {
            for line in self.recording.lines() {
                file.write(&line)?;
            }
            Ok(file)
        });
        let header = &self.recording.header;
        match opened {
            Ok(file) => {
                record(format!(
                    "BATTLE replay recorded id={} level={} seed={} revision={} parent={} steps={} \
file={:?}",
                    header.id,
                    header.level,
                    header.seed,
                    self.recording.revision(),
                    header
                        .parent
                        .as_ref()
                        .map_or("none", |parent| parent.id.as_str()),
                    self.recording.end(),
                    replay_path(&directory, &header.id).display().to_string()
                ));
                self.file = Some(file);
            }
            Err(error) => self.write_failed(&error),
        }
    }

    /// Appends `line` to the file; the line's length, or `None` when there is no file.
    fn write(&mut self, line: &ReplayLine) -> Option<u64> {
        let outcome = self.file.as_mut()?.write(line);
        match outcome {
            Ok(length) => Some(length),
            Err(error) => {
                self.write_failed(&error);
                None
            }
        }
    }

    /// The recording goes on in memory only; the timeline view says so.
    fn write_failed(&mut self, error: &std::io::Error) {
        self.file = None;
        record(format!(
            "BATTLE replay write_failed id={} error={:?}",
            self.id(),
            error.to_string()
        ));
        self.problem = Some(format!("the replay file could not be written: {error}"));
    }
}

/// Whether `runtime`'s battle is over.
fn battle_ended(runtime: &BattleRuntime) -> Result<bool, ReplayError> {
    let state = runtime.resource(STATE_RESOURCE)?;
    Ok(state
        .as_ref()
        .and_then(|state| state.get("phase"))
        .and_then(serde_json::Value::as_str)
        == Some(ENDED_PHASE))
}

/// The first way `found` differs from `expected`, when it does: decisions, then dice, then events,
/// then the error, then whether the tick ran.
pub fn first_difference(
    step: u32,
    expected: &TickTrace,
    found: &TickTrace,
) -> Option<DivergenceView> {
    fn compare<T: PartialEq + Serialize>(
        step: u32,
        kind: &str,
        expected: &[T],
        found: &[T],
    ) -> Option<DivergenceView> {
        (0..expected.len().max(found.len())).find_map(|index| {
            let (wanted, got) = (expected.get(index), found.get(index));
            (wanted != got).then(|| DivergenceView {
                step,
                what: format!("{kind} {}", index + 1),
                expected: shortened(wanted),
                found: shortened(got),
            })
        })
    }
    let whole = |what: &str, expected: String, found: String| DivergenceView {
        step,
        what: what.to_owned(),
        expected,
        found,
    };
    compare(step, "decision", &expected.decisions, &found.decisions)
        .or_else(|| compare(step, "roll", &expected.rolls, &found.rolls))
        .or_else(|| compare(step, "event", &expected.events, &found.events))
        .or_else(|| {
            (expected.error != found.error).then(|| {
                whole(
                    "error",
                    shortened(expected.error.as_ref()),
                    shortened(found.error.as_ref()),
                )
            })
        })
        .or_else(|| {
            (expected.ran != found.ran)
                .then(|| whole("ran", expected.ran.to_string(), found.ran.to_string()))
        })
}

/// `value` as JSON, cut to [`MAXIMUM_DIVERGENCE_TEXT_CHARS`] characters; `none` when absent.
fn shortened<T: Serialize>(value: Option<&T>) -> String {
    let Some(value) = value else {
        return "none".to_owned();
    };
    let text = serde_json::to_string(value).unwrap_or_else(|error| error.to_string());
    match text.char_indices().nth(MAXIMUM_DIVERGENCE_TEXT_CHARS) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// `<level>-<unix ms>-<n>`, with the level cut to keep the id short.
fn new_replay_id(level: &str) -> String {
    let number = NEXT_REPLAY.fetch_add(1, Ordering::Relaxed);
    let level: String = level
        .chars()
        .filter(|letter| letter.is_ascii_alphanumeric() || "-_".contains(*letter))
        .take(MAXIMUM_REPLAY_ID_CHARS / 2)
        .collect();
    format!("{level}-{}-{number}", now_ms())
}

fn replay_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.{REPLAY_EXTENSION}"))
}

/// Hard upper bound on bytes read when loading a saved replay file (`32 MiB`).
const MAX_REPLAY_READ_BYTES: u64 = 32 * 1024 * 1024;

#[cfg(unix)]
const O_NOFOLLOW: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64"),
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "arm", target_arch = "aarch64")),
    ))]
    {
        0o400_000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android",
    )))]
    {
        0
    }
};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn open_regular_file_no_follow(path: &Path) -> std::io::Result<File> {
    let link_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "replay path is not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if O_NOFOLLOW != 0 {
            options.custom_flags(O_NOFOLLOW);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let opened_meta = file.metadata()?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "replay path is not a regular file",
        ));
    }
    Ok(file)
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// Whether `id` can name a replay file: letters, digits, `-` and `_`, not too long, and never a
/// Windows reserved DOS device name.
pub fn is_replay_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAXIMUM_REPLAY_ID_CHARS
        && id
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || "-_".contains(letter))
        && !is_windows_reserved_device_name(id)
}

/// Reads saved replay `id` from `directory`.
pub fn read_replay(directory: &Path, id: &str) -> Result<Recording, ReplayError> {
    read_replay_with_limit(
        directory,
        id,
        MAX_REPLAY_READ_BYTES.min(MAXIMUM_REPLAY_FILE_BYTES),
    )
}

fn read_replay_with_limit(
    directory: &Path,
    id: &str,
    max_bytes: u64,
) -> Result<Recording, ReplayError> {
    if !is_replay_id(id) {
        return Err(ReplayError::InvalidId);
    }
    let path = replay_path(directory, id);
    let unreadable = |reason: String| ReplayError::Unreadable {
        id: id.to_owned(),
        reason,
    };
    let link_meta = std::fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReplayError::Unknown(id.to_owned())
        } else {
            unreadable(error.to_string())
        }
    })?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(unreadable("replay path is not a regular file".to_owned()));
    }
    if link_meta.len() > max_bytes {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let file = open_regular_file_no_follow(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReplayError::Unknown(id.to_owned())
        } else {
            unreadable(error.to_string())
        }
    })?;
    if file.metadata().is_ok_and(|meta| meta.len() > max_bytes) {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let mut raw = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|error| unreadable(error.to_string()))?;
    if u64::try_from(raw.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ReplayError::TooLarge(id.to_owned()));
    }
    let mut lines = BufReader::new(raw.as_slice()).lines();
    let first = lines
        .next()
        .ok_or_else(|| unreadable("it is empty".to_owned()))?
        .map_err(|error| unreadable(error.to_string()))?;
    let header = match serde_json::from_str::<ReplayLine>(&first) {
        Ok(ReplayLine::Header(header)) => header,
        Ok(_) => return Err(unreadable("its first line is not a header".to_owned())),
        Err(error) => return Err(unreadable(format!("line 1: {error}"))),
    };
    if header.version != REPLAY_FORMAT_VERSION {
        return Err(unreadable(format!(
            "it is format version {}, this host reads {REPLAY_FORMAT_VERSION}",
            header.version
        )));
    }
    let mut recording = Recording {
        header,
        steps: Vec::new(),
        checkpoints: BTreeMap::new(),
        revisions: BTreeMap::new(),
        narrations: BTreeMap::new(),
    };
    for (index, line) in lines.enumerate() {
        let number = index + 2;
        let line = line.map_err(|error| unreadable(error.to_string()))?;
        match serde_json::from_str::<ReplayLine>(&line) {
            Ok(ReplayLine::Step(step)) if step.step == recording.end() + 1 => {
                recording.push_step(step);
            }
            Ok(ReplayLine::Step(step)) => {
                return Err(unreadable(format!(
                    "line {number}: step {} is out of order",
                    step.step
                )));
            }
            Ok(ReplayLine::Checkpoint { step, checkpoint }) if step <= recording.end() => {
                recording.insert_checkpoint(step, checkpoint);
            }
            Ok(ReplayLine::Checkpoint { step, .. }) => {
                return Err(unreadable(format!(
                    "line {number}: checkpoint {step} comes before its step"
                )));
            }
            Ok(ReplayLine::Revision {
                step,
                script_revision,
            }) => {
                recording.revisions.insert(step, script_revision);
            }
            Ok(ReplayLine::Narration { step, narration }) if step <= recording.end() => {
                recording.narrations.insert(step, narration);
            }
            Ok(ReplayLine::Narration { step, .. }) => {
                return Err(unreadable(format!(
                    "line {number}: narration {step} comes before its step"
                )));
            }
            Ok(ReplayLine::Header(_)) => {
                return Err(unreadable(format!("line {number}: a second header")));
            }
            Err(error) => return Err(unreadable(format!("line {number}: {error}"))),
        }
    }
    if !recording.checkpoints.contains_key(&0) {
        return Err(unreadable("it has no checkpoint at step 0".to_owned()));
    }
    Ok(recording)
}

/// The saved replays in `directory` (of `level` when given), newest first. Files that are not
/// replays are left out.
pub fn list_replays(directory: &Path, level: Option<&str>) -> ReplayList {
    let mut replays: Vec<ReplayEntry> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some(REPLAY_EXTENSION) {
                return None;
            }
            let bytes = entry.metadata().ok()?.len();
            let mut first = String::new();
            BufReader::new(File::open(&path).ok()?)
                .read_line(&mut first)
                .ok()?;
            let ReplayLine::Header(header) = serde_json::from_str(&first).ok()? else {
                return None;
            };
            Some(ReplayEntry {
                id: header.id,
                level: header.level,
                recorded_at_ms: header.recorded_at_ms,
                parent: header.parent.map(|parent| parent.id),
                bytes,
            })
        })
        .filter(|entry| level.is_none_or(|level| entry.level == level))
        .collect();
    replays.sort_by(|first, second| {
        (second.recorded_at_ms, &second.id).cmp(&(first.recorded_at_ms, &first.id))
    });
    replays.truncate(MAXIMUM_LISTED_REPLAYS);
    ReplayList { replays }
}

/// Logs a replay loaded in `elapsed_ms`.
pub fn log_loaded(timeline: &Timeline, elapsed_ms: u128) {
    let recording = timeline.recording();
    record(format!(
        "BATTLE replay loaded id={} level={} steps={} turns={} revision={} scripts_changed={} \
ms={elapsed_ms}",
        recording.header.id,
        recording.header.level,
        recording.end(),
        recording.turns(),
        recording.revision(),
        timeline.scripts_changed()
    ));
}

#[cfg(test)]
mod replay_hardening_tests {
    use super::*;

    #[test]
    fn replay_id_rejects_windows_reserved_dos_device_names() {
        for reserved in [
            "con", "CON", "prn", "aux", "AUX", "nul", "NUL", "com1", "COM9", "lpt1", "LPT9",
        ] {
            assert!(
                !is_replay_id(reserved),
                "reserved DOS device name {reserved} must be rejected"
            );
            assert!(matches!(
                read_replay(Path::new("."), reserved),
                Err(ReplayError::InvalidId)
            ));
        }
        assert!(is_replay_id("console-1"));
        assert!(is_replay_id("church-1234-0"));
    }

    #[test]
    fn read_replay_rejects_oversized_files_and_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let big = dir.path().join("oversized.jsonl");
        std::fs::write(&big, vec![b'x'; 512]).expect("write oversized");
        assert!(matches!(
            read_replay_with_limit(dir.path(), "oversized", 128),
            Err(ReplayError::TooLarge(id)) if id == "oversized"
        ));

        let outside = dir.path().join("outside-target.txt");
        std::fs::write(&outside, b"{}").expect("write outside");
        let link = dir.path().join("linked.jsonl");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
        if linked {
            assert!(matches!(
                read_replay(dir.path(), "linked"),
                Err(ReplayError::Unreadable { .. })
            ));
        }
    }
}
