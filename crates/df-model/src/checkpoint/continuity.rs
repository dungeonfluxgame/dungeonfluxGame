use df_types::{ClientBindingId, MemberId, RevisionLabel, SessionRevision};

use super::core::{
    AudienceScope, Basis, ContentDigest, ContentReference, EntityId, FactId, JobId, LogicalTime,
    RecordId, ResolutionId, RuleReference, WindowId,
};
use super::media::{
    AssetDemand, AssetDependency, AssetJobState, BookendPlan, CanonicalPack, ContentAdmission,
    ContentCandidate, CriticalCueEligibility, ExportGrant, ItemOrigin, NarrativeMoment,
    PrefetchPolicy, RecoveryState, SceneIdentityRevision, ShotPlan,
};
use super::world::AcceptedChoice;

/// Source-defined character creation is pending until its legal offers are accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreationPhase {
    Selecting,
    AwaitingValidation,
    Accepted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterDraft {
    pub entity: EntityId,
    pub member: MemberId,
    pub ancestry: Option<ContentReference>,
    pub background: Option<ContentReference>,
    pub classes: Vec<ContentReference>,
    pub choices: Vec<AcceptedChoice>,
    pub phase: CreationPhase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SimulationTier {
    Active,
    Scheduled,
    Dormant,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntitySimulation {
    pub entity: EntityId,
    pub tier: SimulationTier,
    pub policy: ContentReference,
    pub last_advanced: LogicalTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatchUpCursor {
    pub last_processed: Option<RecordId>,
    pub pending_events: Vec<RecordId>,
    pub policy: ContentReference,
    pub time: LogicalTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentalState {
    pub location: EntityId,
    pub definition: ContentReference,
    pub change_facts: Vec<FactId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TravelLeg {
    pub id: RecordId,
    pub travelers: Vec<EntityId>,
    pub from: EntityId,
    pub destination: EntityId,
    pub route: ContentReference,
    pub starts: LogicalTime,
    pub arrives: LogicalTime,
    pub source: RuleReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WitnessRecord {
    pub id: RecordId,
    pub observer: EntityId,
    pub fact: FactId,
    pub perceived_at: LogicalTime,
    pub source: ContentReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RumorTransmission {
    pub id: RecordId,
    pub claim: RecordId,
    pub sender: EntityId,
    pub recipient: EntityId,
    pub evidence: Vec<FactId>,
    pub policy: ContentReference,
    pub remaining_hops: u32,
    pub audience: AudienceScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalEntry {
    pub id: RecordId,
    pub source_facts: Vec<FactId>,
    pub attributed_claims: Vec<RecordId>,
    pub audience: AudienceScope,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemorySummary {
    pub id: RecordId,
    pub episodes: Vec<RecordId>,
    pub derived_claims: Vec<RecordId>,
    pub source_digest: ContentDigest,
    pub source_revision: SessionRevision,
    pub summarizer: RevisionLabel,
    pub model: RevisionLabel,
    pub policy: ContentReference,
    pub audience: AudienceScope,
    pub text: String,
    pub incomplete: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetrievalPurpose {
    NpcContext,
    PlayerRecall,
    RecapHistory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetrievalRequest {
    pub id: RecordId,
    pub basis: Basis,
    pub observer: MemberId,
    pub purpose: RetrievalPurpose,
    pub topics: Vec<ContentReference>,
    pub entities: Vec<EntityId>,
    pub from: LogicalTime,
    pub through: LogicalTime,
    /// Aggregate count of episode, fact, attributed-claim and snippet entries.
    pub maximum_items: u32,
    /// Aggregate UTF-8 snippet bytes retained in the selected result.
    pub maximum_bytes: u64,
    /// The admitted native tokenizer enforces this bound before candidate acceptance.
    pub maximum_tokens: u64,
    pub access_generation: u64,
    pub index_generation: u64,
    pub source_digest: ContentDigest,
    pub policy: ContentReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetrievedMemory {
    pub request: RecordId,
    pub episodes: Vec<RecordId>,
    pub facts: Vec<FactId>,
    pub attributed_claims: Vec<RecordId>,
    pub snippets: Vec<String>,
    pub source_revision: SessionRevision,
    pub index_generation: u64,
    pub access_generation: u64,
    pub incomplete: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsolidationCandidate {
    pub id: RecordId,
    pub job: JobId,
    pub basis: Basis,
    pub episodes: Vec<RecordId>,
    pub summaries: Vec<RecordId>,
    pub source_digest: ContentDigest,
    pub source_revision: SessionRevision,
    pub access_generation: u64,
    pub index_generation: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SecretPolicy {
    pub holder: EntityId,
    pub claims: Vec<RecordId>,
    pub policy: ContentReference,
    pub permitted_audience: AudienceScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NpcState {
    pub entity: EntityId,
    pub role: ContentReference,
    pub personality: ContentReference,
    pub motivations: Vec<ContentReference>,
    pub goals: Vec<ContentReference>,
    pub needs: Vec<ContentReference>,
    pub fears: Vec<ContentReference>,
    pub known_facts: Vec<FactId>,
    pub beliefs: Vec<RecordId>,
    pub secrets: Vec<SecretPolicy>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterHook {
    pub id: RecordId,
    pub member: MemberId,
    pub definition: ContentReference,
    pub source_facts: Vec<FactId>,
    pub consent_generation: u64,
    pub audience: AudienceScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoryArc {
    pub id: RecordId,
    pub definition: ContentReference,
    pub phase: ContentReference,
    pub source_facts: Vec<FactId>,
    pub active_hooks: Vec<RecordId>,
}

/// Membership, observed presence, capture and output routing remain distinct authority records.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemotePlayPolicy {
    pub definition: ContentReference,
    pub maximum_participants: u32,
    pub maximum_connections: u32,
    pub maximum_capture_leases: u32,
    pub device_matrix: RevisionLabel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresenceKind {
    Connected,
    Sleeping,
    Disconnected,
    VoluntaryAfk,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParticipantPresence {
    pub member: MemberId,
    pub bindings: Vec<ClientBindingId>,
    pub state: PresenceKind,
    pub policy: ContentReference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioDestination {
    PublicRoom(ClientBindingId),
    PrivateListener {
        member: MemberId,
        binding: ClientBindingId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioOutputLease {
    pub id: RecordId,
    pub destination: AudioDestination,
    pub generation: u64,
    pub audience: AudienceScope,
    pub device_unlocked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureLease {
    pub id: RecordId,
    pub member: MemberId,
    pub binding: ClientBindingId,
    pub generation: u64,
    pub permitted_offer: Option<WindowId>,
    pub format: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioTopology {
    pub policy: ContentReference,
    pub outputs: Vec<AudioOutputLease>,
    pub captures: Vec<CaptureLease>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextualPrivateOffer {
    pub id: RecordId,
    pub member: MemberId,
    pub resolution: ResolutionId,
    pub window: WindowId,
    pub facts: Vec<FactId>,
    pub policy: ContentReference,
    pub access_generation: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KnowledgeCue {
    pub id: RecordId,
    pub source_facts: Vec<FactId>,
    pub audience: AudienceScope,
    pub definition: ContentReference,
}

/// Every family is persisted once here; native owners still authenticate, fence and project it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContinuityState {
    pub creation: Vec<CharacterDraft>,
    pub simulation: Vec<EntitySimulation>,
    pub catch_up: Option<CatchUpCursor>,
    pub environment: Vec<EnvironmentalState>,
    pub travel: Vec<TravelLeg>,
    pub witnesses: Vec<WitnessRecord>,
    pub rumors: Vec<RumorTransmission>,
    pub journal: Vec<JournalEntry>,
    pub summaries: Vec<MemorySummary>,
    pub retrieval: Vec<RetrievalRequest>,
    pub retrieved: Vec<RetrievedMemory>,
    pub consolidation: Vec<ConsolidationCandidate>,
    pub npcs: Vec<NpcState>,
    pub hooks: Vec<CharacterHook>,
    pub arcs: Vec<StoryArc>,
    pub remote: Option<RemotePlayPolicy>,
    pub presence: Vec<ParticipantPresence>,
    pub audio: Option<AudioTopology>,
    pub private_offers: Vec<ContextualPrivateOffer>,
    pub knowledge_cues: Vec<KnowledgeCue>,
    pub moments: Vec<NarrativeMoment>,
    pub demands: Vec<AssetDemand>,
    pub asset_jobs: Vec<AssetJobState>,
    pub asset_dependencies: Vec<AssetDependency>,
    pub canonical_packs: Vec<CanonicalPack>,
    pub shots: Vec<ShotPlan>,
    pub prefetch: Option<PrefetchPolicy>,
    pub scenes: Vec<SceneIdentityRevision>,
    pub item_origins: Vec<ItemOrigin>,
    pub bookends: Vec<BookendPlan>,
    pub exports: Vec<ExportGrant>,
    pub critical_cues: Vec<CriticalCueEligibility>,
    pub content_candidates: Vec<ContentCandidate>,
    pub content_admissions: Vec<ContentAdmission>,
    pub recovery: RecoveryState,
}
