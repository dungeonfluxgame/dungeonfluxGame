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
mod storage;
mod timeline;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use df_battle_script::{BattleCheckpoint, BattleError, TickTrace};

use crate::narration::NarratedLine;

pub use self::storage::{is_replay_id, list_replays, read_replay};
pub use self::timeline::{Advance, Timeline, first_difference, log_loaded};

/// The replay file format's version, in every header.
pub const REPLAY_FORMAT_VERSION: u32 = 1;

/// Maximum recorded steps retained in memory per [`Recording`].
pub const MAX_RECORDED_STEPS: usize = 4_096;
/// Maximum checkpoints retained in memory per [`Recording`] (step 0 is always retained).
pub const MAX_RECORDED_CHECKPOINTS: usize = 256;

pub(super) fn record(line: String) {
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
    pub(super) fn of(turn: Option<&serde_json::Value>) -> Self {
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
    /// [`df_battle_script::BattleRuntime::script_revision`] when the recording began.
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

    pub(super) fn mark_at(&self, position: u32) -> &TurnMark {
        match position {
            0 => &self.header.opening,
            step => self
                .find_step(step)
                .map_or(&self.header.opening, |entry| &entry.turn),
        }
    }

    pub(super) fn turns(&self) -> usize {
        self.steps.iter().filter(|step| step.turn_start).count()
    }

    /// The recording as its file's lines, in order.
    pub(super) fn lines(&self) -> Vec<ReplayLine> {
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
    pub(super) fn revision(&self) -> &str {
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
