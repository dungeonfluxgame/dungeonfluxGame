use std::mem::size_of;

use df_types::{ClientBindingId, MemberId, OperationId, RevisionLabel, SessionRevision};

use super::continuity::{CharacterDraft, RetrievedMemory};
use super::core::{
    Basis, ContentReference, EntityId, JobId, LogicalTime, RecordId, ResolutionId, TimerId,
    WindowId,
};
use super::media::AssetReference;
use super::retained_heap::RetainedHeap;

/// Source-labelled commands contain input data only; the session authenticates the sender,
/// and rules validate mechanics before engine candidates can be committed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameCommand {
    SelectChoice {
        resolution: ResolutionId,
        window: WindowId,
        offer: RevisionLabel,
        option: RevisionLabel,
    },
    /// Requests the pending server-owned draw; client data cannot choose its outcome.
    /// ```compile_fail
    /// use df_model::checkpoint::{GameCommand, ResolutionId, WindowId};
    /// let request = GameCommand::SubmitRoll {
    ///     resolution: ResolutionId::from_bytes(&[1; 16]).unwrap(),
    ///     window: WindowId::from_bytes(&[2; 16]).unwrap(),
    ///     values: vec![20],
    /// };
    /// ```
    SubmitRoll {
        resolution: ResolutionId,
        window: WindowId,
    },
    SelectReaction {
        resolution: ResolutionId,
        window: WindowId,
        offer: RevisionLabel,
        option: RevisionLabel,
    },
    ProposeAction {
        actor: EntityId,
        action: ContentReference,
        targets: Vec<EntityId>,
        choices: Vec<(RevisionLabel, RevisionLabel)>,
    },
    SubmitCharacterDraft {
        draft: CharacterDraft,
    },
    Speak {
        speaker: EntityId,
        text: String,
        conversation: Option<RecordId>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostCommand {
    ResolveRuling {
        resolution: ResolutionId,
        window: WindowId,
        offer: RevisionLabel,
        option: RevisionLabel,
    },
    SetPause {
        paused: bool,
        policy: ContentReference,
    },
    RequestCheckpoint,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandInput {
    pub basis: Basis,
    pub observed_revision: SessionRevision,
    pub operation: OperationId,
    pub member: MemberId,
    pub command: GameCommand,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostInput {
    pub basis: Basis,
    pub operation: OperationId,
    pub host: MemberId,
    pub command: HostCommand,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeFailure {
    Unavailable,
    Deadline,
    Cancelled,
    Capacity,
    Stale,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JobOutcome {
    Ai {
        semantic_output: String,
        policy: ContentReference,
        model: RevisionLabel,
    },
    Media {
        asset: AssetReference,
        demand: RecordId,
    },
    MemoryCandidates {
        records: Vec<RetrievedMemory>,
    },
    JobCancelled {
        target: JobId,
    },
    TimerCancelled {
        target: TimerId,
    },
    Failed(NativeFailure),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobCompletion {
    pub basis: Basis,
    pub operation: OperationId,
    pub job: JobId,
    pub generation: u64,
    pub outcome: JobOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimerExpiry {
    pub basis: Basis,
    pub timer: TimerId,
    pub generation: u64,
    pub observed_time: LogicalTime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentationObservation {
    Started,
    Finished,
    Skipped,
    Failed,
    Expired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresentationReport {
    pub basis: Basis,
    pub binding: ClientBindingId,
    pub cue: RecordId,
    pub observation: PresentationObservation,
    pub presentation_ticks: u64,
}

/// Native completion/timer variants are never accepted by the client DTO mapper.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GameInput {
    Game(CommandInput),
    Host(HostInput),
    Job(JobCompletion),
    Timer(TimerExpiry),
    Presentation(PresentationReport),
}

impl GameInput {
    /// Counts retained capacities for owner queue admission; not sender-reported bytes.
    pub fn retained_bytes(&self) -> Option<usize> {
        size_of::<Self>().checked_add(self.retained_heap()?)
    }

    pub fn retained_heap_bytes(&self) -> Option<usize> {
        self.retained_heap()
    }
}
