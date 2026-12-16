use df_types::{MemberId, OperationId, RevisionLabel, SessionRevision};

use super::continuity::ContinuityState;
use super::core::{
    AudienceScope, Basis, ContentReference, EffectId, EntityId, ExecutionMode, FactId, JobId,
    LogicalTime, MembershipLink, Position, RecordId, ResolutionId, RuleReference, TimerId,
    WindowId,
};
use super::tactical::EncounterState;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorldEntity {
    pub id: EntityId,
    pub definition: ContentReference,
    pub location: Option<EntityId>,
    pub position: Option<Position>,
    pub identity_revision: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterState {
    pub entity: EntityId,
    pub build: ContentReference,
    pub owner: MemberId,
    pub choices: Vec<AcceptedChoice>,
}

/// Source-supplied interval; no universal hit-point/slot/currency cap is invented here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceState {
    pub owner: EntityId,
    pub resource: RevisionLabel,
    pub value: i64,
    pub minimum: i64,
    pub maximum: i64,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryItem {
    pub item: EntityId,
    pub owner: EntityId,
    pub quantity: u64,
    pub source: RuleReference,
    pub origin: ContentReference,
    pub attunement_owner: Option<EntityId>,
}

/// Actual observed die result, never a future seed or request to generate a draw.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActualDraw {
    pub operation: OperationId,
    pub ordinal: u32,
    pub resolution: ResolutionId,
    pub window: WindowId,
    pub sides: u32,
    pub value: u32,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedChoice {
    pub participant: MemberId,
    pub offer: RevisionLabel,
    pub selected: RevisionLabel,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceSpend {
    pub owner: EntityId,
    pub resource: RevisionLabel,
    pub amount: u64,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopedRuling {
    pub adjudicator: MemberId,
    pub selected: RevisionLabel,
    pub source: RuleReference,
    pub audience: AudienceScope,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TriggerPhase {
    BeforeDraw,
    AfterDraw,
    BeforeConsequence,
    AfterConsequence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolutionWindow {
    pub id: WindowId,
    pub phase: TriggerPhase,
    pub causal_fact: FactId,
    pub source: RuleReference,
    pub timer: Option<TimerId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfferedResponse {
    pub participant: MemberId,
    pub offer: RevisionLabel,
    pub options: Vec<RevisionLabel>,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingInput {
    Choice {
        remaining: Vec<OfferedResponse>,
    },
    Roll {
        participant: MemberId,
        sides: Vec<u32>,
        source: RuleReference,
    },
    Reaction {
        remaining: Vec<OfferedResponse>,
    },
    Ruling {
        permitted: Vec<OfferedResponse>,
        source: RuleReference,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingResolution {
    pub id: ResolutionId,
    pub basis: Basis,
    pub continuation: RevisionLabel,
    pub window: ResolutionWindow,
    pub next: PendingInput,
    pub choices: Vec<AcceptedChoice>,
    pub draw_ordinals: Vec<(OperationId, u32)>,
    pub spent: Vec<ResourceSpend>,
    pub rulings: Vec<ScopedRuling>,
}

/// Typed committed facts retain order, causal linkage and authorized disclosure metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FactValue {
    EntityCreated {
        entity: EntityId,
        definition: ContentReference,
    },
    EntityMoved {
        entity: EntityId,
        destination: EntityId,
        position: Position,
    },
    ResourceChanged {
        entity: EntityId,
        resource: RevisionLabel,
        before: i64,
        after: i64,
        source: RuleReference,
    },
    DrawAccepted {
        operation: OperationId,
        ordinal: u32,
    },
    ChoiceAccepted {
        resolution: ResolutionId,
        window: WindowId,
        choice: AcceptedChoice,
    },
    RulingAccepted {
        resolution: ResolutionId,
        window: WindowId,
        ruling: ScopedRuling,
    },
    TimeAdvanced {
        before: LogicalTime,
        after: LogicalTime,
    },
    ContentEvent {
        definition: ContentReference,
        subjects: Vec<EntityId>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GameFact {
    pub id: FactId,
    pub revision: SessionRevision,
    pub operation: OperationId,
    pub ordinal: u32,
    pub cause: Option<FactId>,
    pub audience: AudienceScope,
    pub value: FactValue,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedDecision {
    pub operation: OperationId,
    pub revision: SessionRevision,
    pub facts: Vec<FactId>,
    pub draws: Vec<u32>,
    pub effects: Vec<EffectId>,
    pub source_policy: RevisionLabel,
    pub semantic_output: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectKind {
    RunAi,
    RunMedia,
    LoadMemoryCandidates,
    ArmTimer,
    CancelJob,
    CancelTimer,
    PublishPresentation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DurableStatus {
    Pending,
    Claimed,
    SentUnknown,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DurableIntent {
    pub id: EffectId,
    pub basis: Basis,
    pub operation: OperationId,
    pub slot: u32,
    pub kind: EffectKind,
    pub job: Option<JobId>,
    pub timer: Option<TimerId>,
    pub generation: u64,
    pub status: DurableStatus,
    pub definition: ContentReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedTimer {
    pub id: TimerId,
    pub basis: Basis,
    pub generation: u64,
    pub due: LogicalTime,
    pub source: RuleReference,
    pub status: DurableStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveEffect {
    pub id: RecordId,
    pub source: RuleReference,
    pub origin: FactId,
    pub source_entity: Option<EntityId>,
    pub targets: Vec<EntityId>,
    pub starts: LogicalTime,
    pub expires: Option<LogicalTime>,
    pub concentration_owner: Option<EntityId>,
    pub choices: Vec<AcceptedChoice>,
}

/// Beliefs remain attributed claims, distinct from canonical truth.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttributedClaim {
    pub id: RecordId,
    pub holder: EntityId,
    pub subject: EntityId,
    pub claim: String,
    pub evidence: Vec<FactId>,
    pub audience: AudienceScope,
    pub source: ContentReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnowledgeGrant {
    pub observer: MemberId,
    pub fact: FactId,
    pub source: FactId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryEpisode {
    pub id: RecordId,
    pub holder: EntityId,
    pub source_facts: Vec<FactId>,
    pub retained_text: String,
    pub audience: AudienceScope,
    pub source_revision: SessionRevision,
}

/// Pure persistent state records. They carry admitted content policy, never execute scripts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScheduledEvent {
    pub id: RecordId,
    pub entity: EntityId,
    pub due: LogicalTime,
    pub definition: ContentReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThreatClock {
    pub id: RecordId,
    pub definition: ContentReference,
    pub progress: u64,
    pub capacity: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Relationship {
    pub subject: EntityId,
    pub object: EntityId,
    pub policy: ContentReference,
    /// Authored categorical projection; it remains separate from all seven axes.
    pub state: RevisionLabel,
    pub trust: RelationshipAxisState,
    pub affection: RelationshipAxisState,
    pub respect: RelationshipAxisState,
    pub fear: RelationshipAxisState,
    pub suspicion: RelationshipAxisState,
    pub debt: RelationshipAxisState,
    pub familiarity: RelationshipAxisState,
}

/// One opaque authored policy value and its independent causal origin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelationshipAxisState {
    pub value: RevisionLabel,
    pub provenance: RelationshipAxisProvenance,
}

/// Baselines are explicitly authored; changes point to an accepted decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RelationshipAxisProvenance {
    AuthoredBaseline {
        source: ContentReference,
    },
    AcceptedFact {
        source: ContentReference,
        fact: FactId,
        source_policy: RevisionLabel,
        witness: Option<RecordId>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConversationState {
    pub id: RecordId,
    pub participants: Vec<EntityId>,
    pub topic: ContentReference,
    pub accepted_facts: Vec<FactId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Obligation {
    pub id: RecordId,
    pub obligor: EntityId,
    pub beneficiary: EntityId,
    pub definition: ContentReference,
    pub terms: ContentReference,
    pub due: Option<LogicalTime>,
    pub agreement: ObligationAgreement,
    pub status: ObligationStatus,
    /// At most one lifecycle action is accepted before a terminal state.
    pub transition: Option<ObligationTransition>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObligationAgreement {
    pub source: ContentReference,
    pub fact: FactId,
    pub source_policy: RevisionLabel,
    pub at: LogicalTime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObligationStatus {
    Active,
    Fulfilled,
    Broken,
    Expired,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObligationAction {
    Fulfill,
    Break,
    Expire,
    Cancel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObligationTransition {
    pub action: ObligationAction,
    pub source: ContentReference,
    pub fact: FactId,
    pub source_policy: RevisionLabel,
    pub at: LogicalTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NarrativeState {
    pub definition: ContentReference,
    pub active_beats: Vec<ContentReference>,
    pub completed_beats: Vec<ContentReference>,
    pub open_threads: Vec<ContentReference>,
    pub accepted_facts: Vec<FactId>,
    pub remaining_budget: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActivityWindow {
    pub member: MemberId,
    pub started: LogicalTime,
    pub ends: LogicalTime,
    pub observed_facts: Vec<FactId>,
    pub spotlight_opt_in: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TempoState {
    pub policy: ContentReference,
    pub presentation_ticks: u64,
    pub intensity: i64,
    pub inertia: i64,
    pub fatigue: Vec<(ContentReference, u64)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresentationDemand {
    pub id: RecordId,
    pub definition: ContentReference,
    pub audience: AudienceScope,
    pub causal_facts: Vec<FactId>,
    pub source_revision: SessionRevision,
}

/// Owned concrete state, passed by value into a checkpoint and borrowed immutably afterwards.
/// Legal mechanics and current access remain caller-owned; this type preserves their supplied
/// records.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GameState {
    pub mode: ExecutionMode,
    pub logical_time: LogicalTime,
    pub members: Vec<MembershipLink>,
    pub entities: Vec<WorldEntity>,
    pub characters: Vec<CharacterState>,
    pub resources: Vec<ResourceState>,
    pub inventory: Vec<InventoryItem>,
    pub facts: Vec<GameFact>,
    pub draws: Vec<ActualDraw>,
    pub decisions: Vec<AcceptedDecision>,
    pub pending: Vec<PendingResolution>,
    pub intents: Vec<DurableIntent>,
    pub timers: Vec<OwnedTimer>,
    pub active_effects: Vec<ActiveEffect>,
    pub knowledge: Vec<KnowledgeGrant>,
    pub beliefs: Vec<AttributedClaim>,
    pub memories: Vec<MemoryEpisode>,
    pub schedules: Vec<ScheduledEvent>,
    pub threats: Vec<ThreatClock>,
    pub relationships: Vec<Relationship>,
    pub conversations: Vec<ConversationState>,
    pub obligations: Vec<Obligation>,
    pub narrative: NarrativeState,
    pub encounters: Vec<EncounterState>,
    pub activity: Vec<ActivityWindow>,
    pub tempo: TempoState,
    pub presentation: Vec<PresentationDemand>,
    pub continuity: ContinuityState,
}
