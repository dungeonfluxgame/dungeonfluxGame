//! Immutable checkpoint ownership and structural validation. No rules execution or I/O.
//! Catalog correctness, standard-2024 coverage, restore authority and codecs are separate gates.
use std::mem::size_of;

mod continuity;
mod core;
mod inputs;
mod media;
mod retained_heap;
mod tactical;
#[cfg(test)]
mod tests;
mod validation;
mod validation_continuity;
mod validation_media;
mod validation_world;
mod world;

pub use self::continuity::{
    AudioDestination, AudioOutputLease, AudioTopology, CaptureLease, CatchUpCursor, CharacterDraft,
    CharacterHook, ConsolidationCandidate, ContextualPrivateOffer, ContinuityState, CreationPhase,
    EntitySimulation, EnvironmentalState, JournalEntry, KnowledgeCue, MemorySummary, NpcState,
    ParticipantPresence, PresenceKind, RemotePlayPolicy, RetrievalPurpose, RetrievalRequest,
    RetrievedMemory, RumorTransmission, SecretPolicy, SimulationTier, StoryArc, TravelLeg,
    WitnessRecord,
};
pub use self::core::{
    AudienceScope, Basis, CHECKPOINT_SCHEMA, CheckpointError, CheckpointLimits, CheckpointPins,
    ContentDigest, ContentPins, ContentReference, EffectId, EntityId, ExecutionMode, FactId, JobId,
    LogicalTime, MembershipLink, Position, RecordId, ReferenceInventory, ResolutionId,
    ResourceConstraint, RuleReference, RulesMode, RulesPins, TimerId, WindowId,
};
pub use self::inputs::{
    CommandInput, GameCommand, GameInput, HostCommand, HostInput, JobCompletion, JobOutcome,
    NativeFailure, PresentationObservation, PresentationReport, TimerExpiry,
};
pub use self::media::{
    AssetDemand, AssetDependency, AssetJobState, AssetKind, AssetLifecycle, AssetReference,
    AssetRequestKey, BookendKind, BookendPlan, BookendSpec, CanonicalPack, CharacterAppearance,
    ContentAdmission, ContentCandidate, ContentValidation, CriticalCueEligibility, DemandPriority,
    EntityIdentityRevision, ExportGrant, FactSelection, ItemOrigin, LostGameRange, NarrativeMoment,
    PerformanceHint, PrefetchPolicy, RecoveryState, RestoreKind, RestoreOrigin,
    SceneIdentityRevision, ShotPlan, VisualBible,
};
pub use self::tactical::{
    EncounterState, Provocation, REACTION_WINDOW_MILLIS, ReactionWindow, TacticalSnapshot,
};
pub use self::world::{
    AcceptedChoice, AcceptedDecision, ActiveEffect, ActivityWindow, ActualDraw, AttributedClaim,
    CharacterState, ConversationState, DurableIntent, DurableStatus, EffectKind, FactValue,
    GameFact, GameState, InventoryItem, KnowledgeGrant, MemoryEpisode, NarrativeState, Obligation,
    ObligationAction, ObligationAgreement, ObligationStatus, ObligationTransition, OfferedResponse,
    OwnedTimer, PendingInput, PendingResolution, PresentationDemand, Relationship,
    RelationshipAxisProvenance, RelationshipAxisState, ResolutionWindow, ResourceSpend,
    ResourceState, ScheduledEvent, ScopedRuling, TempoState, ThreatClock, TriggerPhase,
    WorldEntity,
};

use self::retained_heap::RetainedHeap;
use self::validation::{committed_fact, require, validate_state};

/// Immutable detached checkpoint. Constructor rejection returns no usable checkpoint.
#[derive(Clone, Eq, PartialEq)]
pub struct Checkpoint {
    schema: u16,
    basis: Basis,
    pins: CheckpointPins,
    state: GameState,
}

impl std::fmt::Debug for Checkpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Checkpoint")
            .field("schema", &self.schema)
            .field("basis", &self.basis)
            .finish_non_exhaustive()
    }
}

impl Checkpoint {
    pub fn new(
        schema: u16,
        basis: Basis,
        pins: CheckpointPins,
        state: GameState,
        inventory: ReferenceInventory<'_>,
        limits: CheckpointLimits,
    ) -> Result<Self, CheckpointError> {
        if schema != CHECKPOINT_SCHEMA {
            return Err(CheckpointError::UnsupportedSchema);
        }
        validate_state(&state, basis, &pins, inventory, limits)?;
        let checkpoint = Self {
            schema,
            basis,
            pins,
            state,
        };
        let retained = checkpoint
            .retained_bytes()
            .ok_or(CheckpointError::Capacity)?;
        require(
            retained <= limits.maximum_retained_bytes,
            CheckpointError::Capacity,
        )?;
        Ok(checkpoint)
    }

    pub fn schema(&self) -> u16 {
        self.schema
    }

    pub fn basis(&self) -> Basis {
        self.basis
    }

    pub fn pins(&self) -> &CheckpointPins {
        &self.pins
    }

    pub fn state(&self) -> &GameState {
        &self.state
    }

    /// Borrows an exact retained fact and the accepted decision that produced it.
    /// Seed facts may exist without a decision and return None. This lookup does not
    /// recheck current source/access admission or classify an outcome as successful.
    pub fn committed_outcome(&self, id: FactId) -> Option<(&GameFact, &AcceptedDecision)> {
        committed_fact(&self.state, id)
    }

    pub fn validate_resume(
        &self,
        expected: Basis,
        admitted: &CheckpointPins,
    ) -> Result<&Self, CheckpointError> {
        if self.schema != CHECKPOINT_SCHEMA {
            return Err(CheckpointError::UnsupportedSchema);
        }
        if self.basis.session != expected.session {
            return Err(CheckpointError::WrongSession);
        }
        if self.basis.run != expected.run {
            return Err(CheckpointError::WrongRun);
        }
        if self.basis.revision != expected.revision {
            return Err(CheckpointError::StaleBasis);
        }
        if self.pins.rules != admitted.rules {
            return Err(CheckpointError::RulesMismatch);
        }
        if self.pins.content != admitted.content {
            return Err(CheckpointError::ContentMismatch);
        }
        if self.pins.build != admitted.build {
            return Err(CheckpointError::BuildMismatch);
        }
        if !self.state.continuity.recovery.redacted_records.is_empty() {
            return Err(CheckpointError::RedactedCheckpoint);
        }
        if !self
            .state
            .continuity
            .recovery
            .unavailable_sources
            .is_empty()
        {
            return Err(CheckpointError::UnavailableCheckpoint);
        }
        Ok(self)
    }

    /// Recheck a retained candidate against current inventory and narrower limits before cloning.
    /// Source admission still belongs to the caller; this checks canonical structural lineage.
    pub fn validate_admitted(
        &self,
        expected: Basis,
        admitted: &CheckpointPins,
        inventory: ReferenceInventory<'_>,
        limits: CheckpointLimits,
    ) -> Result<&Self, CheckpointError> {
        self.validate_resume(expected, admitted)?;
        validate_state(&self.state, self.basis, &self.pins, inventory, limits)?;
        let retained = self.retained_bytes().ok_or(CheckpointError::Capacity)?;
        require(
            retained <= limits.maximum_retained_bytes,
            CheckpointError::Capacity,
        )?;
        Ok(self)
    }

    /// Inline object plus all retained Rust allocation capacities; excludes allocator metadata.
    /// Checked arithmetic returns None on overflow, which owner admission must reject.
    pub fn retained_bytes(&self) -> Option<usize> {
        size_of::<Self>().checked_add(self.retained_heap()?)
    }

    pub fn retained_heap_bytes(&self) -> Option<usize> {
        self.retained_heap()
    }
}
