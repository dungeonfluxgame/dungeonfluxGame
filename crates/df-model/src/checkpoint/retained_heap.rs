// Capacity traversal uses the canonical primitive allocation accessors.
// Private traversal counts live allocation capacities, including nested vectors and label strings.
use std::mem::size_of;

use df_types::{
    BuildIdentity, BuildRevision, ClientBindingId, LocaleTag, MemberId, OperationId, RecoveryEpoch,
    RevisionLabel, RunId, SessionId, SessionRevision,
};

use super::Checkpoint;
use super::continuity::{
    AudioDestination, AudioOutputLease, AudioTopology, CaptureLease, CatchUpCursor, CharacterDraft,
    CharacterHook, ConsolidationCandidate, ContextualPrivateOffer, ContinuityState, CreationPhase,
    EntitySimulation, EnvironmentalState, JournalEntry, KnowledgeCue, MemorySummary, NpcState,
    ParticipantPresence, PresenceKind, RemotePlayPolicy, RetrievalPurpose, RetrievalRequest,
    RetrievedMemory, RumorTransmission, SecretPolicy, SimulationTier, StoryArc, TravelLeg,
    WitnessRecord,
};
use super::core::{
    AudienceScope, Basis, CheckpointPins, ContentDigest, ContentPins, ContentReference, EffectId,
    EntityId, ExecutionMode, FactId, JobId, LogicalTime, MembershipLink, Position, RecordId,
    ResolutionId, ResourceConstraint, RuleReference, RulesMode, RulesPins, TimerId, WindowId,
};
use super::inputs::{
    CommandInput, GameCommand, GameInput, HostCommand, HostInput, JobCompletion, JobOutcome,
    NativeFailure, PresentationObservation, PresentationReport, TimerExpiry,
};
use super::media::{
    AssetDemand, AssetDependency, AssetJobState, AssetKind, AssetLifecycle, AssetReference,
    AssetRequestKey, BookendKind, BookendPlan, BookendSpec, CanonicalPack, CharacterAppearance,
    ContentAdmission, ContentCandidate, ContentValidation, CriticalCueEligibility, DemandPriority,
    EntityIdentityRevision, ExportGrant, FactSelection, ItemOrigin, LostGameRange, NarrativeMoment,
    PerformanceHint, PrefetchPolicy, RecoveryState, RestoreKind, RestoreOrigin,
    SceneIdentityRevision, ShotPlan, VisualBible,
};
use super::tactical::{EncounterState, TacticalSnapshot};
use super::world::{
    AcceptedChoice, AcceptedDecision, ActiveEffect, ActivityWindow, ActualDraw, AttributedClaim,
    CharacterState, ConversationState, DurableIntent, DurableStatus, EffectKind, FactValue,
    GameFact, GameState, InventoryItem, KnowledgeGrant, MemoryEpisode, NarrativeState, Obligation,
    ObligationAgreement, ObligationTransition, OfferedResponse, OwnedTimer, PendingInput,
    PendingResolution, PresentationDemand, Relationship, RelationshipAxisProvenance,
    RelationshipAxisState, ResolutionWindow, ResourceSpend, ResourceState, ScheduledEvent,
    ScopedRuling, TempoState, ThreatClock, TriggerPhase, WorldEntity,
};

pub(crate) trait RetainedHeap {
    fn retained_heap(&self) -> Option<usize>;
}

impl<T: RetainedHeap> RetainedHeap for Vec<T> {
    fn retained_heap(&self) -> Option<usize> {
        self.iter().try_fold(
            self.capacity().checked_mul(size_of::<T>())?,
            |sum, value| sum.checked_add(value.retained_heap()?),
        )
    }
}

impl<T: RetainedHeap> RetainedHeap for Option<T> {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Some(value) => value.retained_heap(),
            None => Some(0),
        }
    }
}

impl RetainedHeap for String {
    fn retained_heap(&self) -> Option<usize> {
        Some(self.capacity())
    }
}

impl RetainedHeap for RevisionLabel {
    fn retained_heap(&self) -> Option<usize> {
        // The primitive owns its allocation; string length would undercount spare capacity.
        Some(self.retained_heap_bytes())
    }
}

impl RetainedHeap for LocaleTag {
    fn retained_heap(&self) -> Option<usize> {
        Some(self.retained_heap_bytes())
    }
}

impl RetainedHeap for BuildIdentity {
    fn retained_heap(&self) -> Option<usize> {
        [
            BuildRevision::Source,
            BuildRevision::Native,
            BuildRevision::Wasm,
            BuildRevision::Configuration,
            BuildRevision::Content,
        ]
        .into_iter()
        .try_fold(0usize, |sum, key| {
            sum.checked_add(self.revision(key).retained_heap()?)
        })
    }
}

impl<A: RetainedHeap, B: RetainedHeap> RetainedHeap for (A, B) {
    fn retained_heap(&self) -> Option<usize> {
        self.0.retained_heap()?.checked_add(self.1.retained_heap()?)
    }
}

macro_rules! no_heap {
    ($($kind:ty),+ $(,)?) => {$(
        impl RetainedHeap for $kind {
            fn retained_heap(&self) -> Option<usize> {
                Some(0)
            }
        }
    )+};
}

no_heap!(
    bool,
    u8,
    u16,
    u32,
    u64,
    i64,
    SessionId,
    MemberId,
    OperationId,
    RunId,
    SessionRevision,
    ClientBindingId,
    RecoveryEpoch,
    Basis,
    ContentDigest,
    RulesMode,
    ExecutionMode,
    LogicalTime,
    Position,
    EntityId,
    FactId,
    ResolutionId,
    WindowId,
    JobId,
    TimerId,
    EffectId,
    RecordId,
    MembershipLink,
    KnowledgeGrant,
    EffectKind,
    DurableStatus,
    TriggerPhase,
    CreationPhase,
    SimulationTier,
    RetrievalPurpose,
    PresenceKind,
    AudioDestination,
    AssetKind,
    DemandPriority,
    AssetLifecycle,
    BookendKind,
    ContentValidation,
    RestoreKind,
    RestoreOrigin,
    LostGameRange,
    NativeFailure,
    TimerExpiry,
    PresentationObservation,
    PresentationReport
);

macro_rules! record_heap {
    ($kind:ty; $($field:ident),+ $(,)?) => {
        impl RetainedHeap for $kind {
            fn retained_heap(&self) -> Option<usize> {
                let mut sum = 0usize;
                $(sum = sum.checked_add(self.$field.retained_heap()?)?;)+
                Some(sum)
            }
        }
    };
}

record_heap!(RulesPins; ruleset, catalog, source_manifest, handler);
record_heap!(ContentPins; content, package);
record_heap!(CheckpointPins; rules, content, build);
record_heap!(RuleReference; catalog, source, entry, clause);
record_heap!(ContentReference; package, entry);
record_heap!(WorldEntity; definition, identity_revision);
record_heap!(CharacterState; build, choices);
record_heap!(ResourceState; resource, source);
record_heap!(ResourceConstraint; resource, source);
record_heap!(InventoryItem; source, origin);
record_heap!(ActualDraw; source);
record_heap!(AcceptedChoice; offer, selected, source);
record_heap!(ResourceSpend; resource, source);
record_heap!(ScopedRuling; selected, source, audience);
record_heap!(ResolutionWindow; source);
record_heap!(OfferedResponse; offer, options, source);
record_heap!(
    PendingResolution;
    continuation, window, next, choices, draw_ordinals, spent, rulings
);
record_heap!(GameFact; audience, value);
record_heap!(AcceptedDecision; facts, draws, effects, source_policy, semantic_output);
record_heap!(DurableIntent; definition);
record_heap!(OwnedTimer; source);
record_heap!(ActiveEffect; source, targets, choices);
record_heap!(AttributedClaim; claim, evidence, audience, source);
record_heap!(MemoryEpisode; source_facts, retained_text, audience);
record_heap!(ScheduledEvent; definition);
record_heap!(ThreatClock; definition);
record_heap!(RelationshipAxisState; value, provenance);
record_heap!(
    Relationship;
    policy, state, trust, affection, respect, fear, suspicion, debt, familiarity
);
record_heap!(ConversationState; participants, topic, accepted_facts);
record_heap!(ObligationAgreement; source, source_policy);
record_heap!(ObligationTransition; source, source_policy);
record_heap!(Obligation; definition, terms, agreement, transition);
record_heap!(
    NarrativeState;
    definition, active_beats, completed_beats, open_threads, accepted_facts
);
record_heap!(TacticalSnapshot; source_revision, scene, layout, actors, state);
record_heap!(
    EncounterState;
    definition, participants, turn_order, objectives, combat_policy, tactical
);
record_heap!(ActivityWindow; observed_facts);
record_heap!(TempoState; policy, fatigue);
record_heap!(PresentationDemand; definition, audience, causal_facts);
record_heap!(
    GameState;
    members, entities, characters, resources, inventory, facts, draws, decisions, pending,
    intents, timers, active_effects, knowledge, beliefs, memories, schedules, threats,
    relationships, conversations, obligations, narrative, encounters, activity, tempo,
    presentation, continuity
);
record_heap!(Checkpoint; pins, state);

record_heap!(CharacterDraft; ancestry, background, classes, choices);
record_heap!(EntitySimulation; policy);
record_heap!(CatchUpCursor; pending_events, policy);
record_heap!(EnvironmentalState; definition, change_facts);
record_heap!(TravelLeg; travelers, route, source);
record_heap!(WitnessRecord; source);
record_heap!(RumorTransmission; evidence, policy, audience);
record_heap!(JournalEntry; source_facts, attributed_claims, audience, text);
record_heap!(MemorySummary; episodes, derived_claims, summarizer, model, policy, audience, text);
record_heap!(RetrievalRequest; topics, entities, policy);
record_heap!(RetrievedMemory; episodes, facts, attributed_claims, snippets);
record_heap!(ConsolidationCandidate; episodes, summaries);
record_heap!(SecretPolicy; claims, policy, permitted_audience);
record_heap!(
    NpcState;
    role, personality, motivations, goals, needs, fears, known_facts, beliefs, secrets
);
record_heap!(CharacterHook; definition, source_facts, audience);
record_heap!(StoryArc; definition, phase, source_facts, active_hooks);
record_heap!(RemotePlayPolicy; definition, device_matrix);
record_heap!(ParticipantPresence; bindings, policy);
record_heap!(AudioOutputLease; audience);
record_heap!(CaptureLease; format);
record_heap!(AudioTopology; policy, outputs, captures);
record_heap!(ContextualPrivateOffer; facts, policy);
record_heap!(KnowledgeCue; source_facts, audience, definition);
record_heap!(AssetReference; key);
record_heap!(
    AssetRequestKey;
    identity, style, voice, provider, model, format, references, audience, parameters
);
record_heap!(
    NarrativeMoment;
    characters, facts, attributed_claims, audience, semantic_focus, identity_revision
);
record_heap!(AssetDemand; key, budget_reservation, policy);
record_heap!(AssetJobState; published);
record_heap!(AssetDependency; asset, prerequisites);
record_heap!(CharacterAppearance; features, outfit, outfit_revision);
record_heap!(
    EntityIdentityRevision;
    revision, character_appearance, source_facts, appearances, voice, sound
);
record_heap!(VisualBible; revision, definition, palette, style, references);
record_heap!(CanonicalPack; revision, bible, identities);
record_heap!(PerformanceHint; definition, voice, emphasis_facts);
record_heap!(ShotPlan; subjects, audience, definition, references, performance);
record_heap!(PrefetchPolicy; definition);
record_heap!(SceneIdentityRevision; revision, source_facts, geometry, canonical_pack);
record_heap!(ItemOrigin; definition, identity_revision);
record_heap!(BookendSpec; audience, locale, policy, budget_reservation);
record_heap!(FactSelection; facts, attributed_claims, audience);
record_heap!(BookendPlan; spec, selection, shots, captions, fallback);
record_heap!(ExportGrant; recipients, selection, assets, rights);
record_heap!(CriticalCueEligibility; audience, ready_assets, policy);
record_heap!(
    ContentCandidate;
    generator, model, policy, template, source, audience, bounded_parameters
);
record_heap!(ContentAdmission; definition, source, handler, ruleset, disclosed_to);
record_heap!(RecoveryState; retired_epochs, lost_ranges, redacted_records, unavailable_sources);
record_heap!(
    ContinuityState;
    creation, simulation, catch_up, environment, travel, witnesses, rumors, journal, summaries,
    retrieval, retrieved, consolidation, npcs, hooks, arcs, remote, presence, audio,
    private_offers, knowledge_cues, moments, demands, asset_jobs, asset_dependencies,
    canonical_packs, shots, prefetch, scenes, item_origins, bookends, exports, critical_cues,
    content_candidates, content_admissions, recovery
);

record_heap!(CommandInput; command);
record_heap!(HostInput; command);
record_heap!(JobCompletion; outcome);

impl RetainedHeap for RelationshipAxisProvenance {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::AuthoredBaseline { source } => source.retained_heap(),
            Self::AcceptedFact {
                source,
                source_policy,
                ..
            } => source
                .retained_heap()?
                .checked_add(source_policy.retained_heap()?),
        }
    }
}

impl RetainedHeap for AudienceScope {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::Members(ids) => ids.retained_heap(),
            Self::Shared | Self::Host => Some(0),
        }
    }
}

impl RetainedHeap for PendingInput {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::Choice { remaining } | Self::Reaction { remaining } => remaining.retained_heap(),
            Self::Roll { sides, source, .. } => {
                sides.retained_heap()?.checked_add(source.retained_heap()?)
            }
            Self::Ruling { permitted, source } => permitted
                .retained_heap()?
                .checked_add(source.retained_heap()?),
        }
    }
}

impl RetainedHeap for FactValue {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::EntityCreated { definition, .. } => definition.retained_heap(),
            Self::EntityMoved { .. } | Self::DrawAccepted { .. } | Self::TimeAdvanced { .. } => {
                Some(0)
            }
            Self::ResourceChanged {
                resource, source, ..
            } => resource
                .retained_heap()?
                .checked_add(source.retained_heap()?),
            Self::ChoiceAccepted { choice, .. } => choice.retained_heap(),
            Self::RulingAccepted { ruling, .. } => ruling.retained_heap(),
            Self::ContentEvent {
                definition,
                subjects,
            } => definition
                .retained_heap()?
                .checked_add(subjects.retained_heap()?),
        }
    }
}

impl RetainedHeap for GameCommand {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::SelectChoice { offer, option, .. }
            | Self::SelectReaction { offer, option, .. } => {
                offer.retained_heap()?.checked_add(option.retained_heap()?)
            }
            Self::SubmitRoll { .. } => Some(0),
            Self::ProposeAction {
                action,
                targets,
                choices,
                ..
            } => action
                .retained_heap()?
                .checked_add(targets.retained_heap()?)?
                .checked_add(choices.retained_heap()?),
            Self::SubmitCharacterDraft { draft } => draft.retained_heap(),
            Self::Speak { text, .. } => text.retained_heap(),
        }
    }
}

impl RetainedHeap for HostCommand {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::ResolveRuling { offer, option, .. } => {
                offer.retained_heap()?.checked_add(option.retained_heap()?)
            }
            Self::SetPause { policy, .. } => policy.retained_heap(),
            Self::RequestCheckpoint => Some(0),
        }
    }
}

impl RetainedHeap for JobOutcome {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::Ai {
                semantic_output,
                policy,
                model,
            } => semantic_output
                .retained_heap()?
                .checked_add(policy.retained_heap()?)?
                .checked_add(model.retained_heap()?),
            Self::Media { asset, .. } => asset.retained_heap(),
            Self::MemoryCandidates { records } => records.retained_heap(),
            Self::JobCancelled { .. } | Self::TimerCancelled { .. } | Self::Failed(_) => Some(0),
        }
    }
}

impl RetainedHeap for GameInput {
    fn retained_heap(&self) -> Option<usize> {
        match self {
            Self::Game(value) => value.retained_heap(),
            Self::Host(value) => value.retained_heap(),
            Self::Job(value) => value.retained_heap(),
            Self::Timer(value) => value.retained_heap(),
            Self::Presentation(value) => value.retained_heap(),
        }
    }
}
