//! Pure narrative proposals over canonical checkpoints; the session owner commits selected state.
mod beat_selection;
mod bookend;
mod combat_bridge;
mod convergence;
pub mod engine;
mod story_blueprint;
mod thread_progress;
mod threat_relevance;

pub use combat_bridge::{
    CombatEventDigest, CombatFeedEvent, CombatMomentKind, CombatNarrativeBeat, GauntletSummary,
    GauntletWave,
};

pub use story_blueprint::{
    CharacterBackstory, CharacterBond, CoherenceIssue, EncounterKind, EvidenceOrderEntry,
    PlotSteeringState, StoryBlueprintView, StoryEncounter, StoryGenre, StorySurprise, SurpriseKind,
    foreshadow_surprises_at, pending_encounters_at, ready_surprises_at, validate_story_coherence,
};

pub use convergence::{
    AdmittedConvergenceDelivery, CheckpointConvergenceProposal, CheckpointConvergenceRequest,
    ConvergenceError, ConvergenceLimits, NarrativeBudgetChange, NarrativeBudgetError,
    NarrativeBudgetLimits, NarrativeBudgetOutcome, NarrativeBudgetProposal, NarrativeBudgetRequest,
    stage_candidate_narrative_budget, stage_checkpoint_convergence,
    stage_checkpoint_narrative_budget,
};

pub use thread_progress::{
    CheckpointProgressError, CheckpointThreadProgressProposal, ProgressError, ProgressLimits,
    ThreadCheckpointRequest, ThreadConsequenceSelection, ThreadDisposition, ThreadProgressEvidence,
    stage_checkpoint_thread_progress,
};

pub use threat_relevance::{
    AdmittedThreatEvidence, ThreatRelevanceError, ThreatRelevanceLimits, ThreatRelevanceRequest,
    ThreatRelevanceSelection, select_threat_relevance,
};

pub use beat_selection::{
    AdmittedBeatAlternative, BeatCause, BeatSelectionError, BeatSelectionLimits,
    CheckpointBeatRequest, stage_checkpoint_beat_selection,
};

pub use bookend::{
    BookendEvidenceError, BookendEvidenceLimits, BookendEvidenceRequest, select_bookend_evidence,
};

pub use engine::{
    EMOTION_DECAY_TURNS_VARIABLE, EXPRESSIVE_TTS_VARIABLE, MAXIMUM_EMOTION_DECAY_TURNS,
    MINIMUM_EMOTION_DECAY_TURNS,
};
