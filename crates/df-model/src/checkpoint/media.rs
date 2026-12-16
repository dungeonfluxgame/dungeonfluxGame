use df_types::{LocaleTag, MemberId, OperationId, RecoveryEpoch, RevisionLabel, SessionRevision};

use super::core::{
    AudienceScope, Basis, ContentDigest, ContentReference, EntityId, ExecutionMode, FactId, JobId,
    LogicalTime, RecordId, ResolutionId, RuleReference,
};
use super::world::DurableStatus;

/// Bytes are immutable df-assets-owned objects; model retains references and lifecycle meaning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetKind {
    Image,
    Audio,
    Video,
    TacticalGeometry,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetReference {
    pub key: RevisionLabel,
    pub digest: ContentDigest,
    pub byte_length: u64,
    pub kind: AssetKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetRequestKey {
    pub schema: u16,
    pub source: ContentDigest,
    pub moment: RecordId,
    pub identity: RevisionLabel,
    pub style: RevisionLabel,
    pub voice: Option<RevisionLabel>,
    pub provider: RevisionLabel,
    pub model: RevisionLabel,
    pub format: RevisionLabel,
    pub references: Vec<AssetReference>,
    pub audience: AudienceScope,
    pub parameters: RevisionLabel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DemandPriority {
    InteractionCritical,
    SoonLikely,
    Optional,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NarrativeMoment {
    pub id: RecordId,
    pub location: EntityId,
    pub characters: Vec<EntityId>,
    pub facts: Vec<FactId>,
    pub attributed_claims: Vec<RecordId>,
    pub audience: AudienceScope,
    pub semantic_focus: ContentReference,
    pub identity_revision: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetDemand {
    pub id: RecordId,
    pub basis: Basis,
    pub key: AssetRequestKey,
    pub priority: DemandPriority,
    pub mode: ExecutionMode,
    pub expires: LogicalTime,
    pub budget_reservation: RevisionLabel,
    pub maximum_bytes: u64,
    pub policy: ContentReference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetLifecycle {
    Missing,
    Queued,
    Generating,
    Ready,
    Failed,
    Cancelled,
    Stale,
    Superseded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetJobState {
    pub job: JobId,
    pub demand: RecordId,
    pub generation: u64,
    pub state: AssetLifecycle,
    pub published: Option<AssetReference>,
    pub dispatch: DurableStatus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetDependency {
    pub asset: AssetReference,
    pub prerequisites: Vec<AssetReference>,
}

/// Accepted cosmetic descriptions only; they never establish rules or equipment statistics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterAppearance {
    pub features: String,
    pub outfit: String,
    pub outfit_revision: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntityIdentityRevision {
    pub entity: EntityId,
    pub revision: RevisionLabel,
    pub character_appearance: Option<CharacterAppearance>,
    pub source_facts: Vec<FactId>,
    pub appearances: Vec<AssetReference>,
    pub voice: Option<AssetReference>,
    pub sound: Vec<AssetReference>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisualBible {
    pub revision: RevisionLabel,
    pub definition: ContentReference,
    pub palette: Vec<RevisionLabel>,
    pub style: String,
    pub references: Vec<AssetReference>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CanonicalPack {
    pub revision: RevisionLabel,
    pub digest: ContentDigest,
    pub bible: VisualBible,
    pub identities: Vec<EntityIdentityRevision>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PerformanceHint {
    pub definition: ContentReference,
    pub voice: Option<AssetReference>,
    pub emphasis_facts: Vec<FactId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShotPlan {
    pub id: RecordId,
    pub moment: RecordId,
    pub subjects: Vec<EntityId>,
    pub audience: AudienceScope,
    pub duration_ticks: u64,
    pub definition: ContentReference,
    pub references: Vec<AssetReference>,
    pub performance: PerformanceHint,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrefetchPolicy {
    pub definition: ContentReference,
    pub maximum_candidates: u32,
    pub maximum_branches: u32,
    pub maximum_bytes: u64,
    pub maximum_duration_ticks: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SceneIdentityRevision {
    pub scene: EntityId,
    pub revision: RevisionLabel,
    pub source_facts: Vec<FactId>,
    pub geometry: AssetReference,
    pub canonical_pack: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemOrigin {
    pub item: EntityId,
    pub award_operation: OperationId,
    pub source_fact: FactId,
    pub definition: ContentReference,
    pub identity_revision: RevisionLabel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BookendKind {
    Recap,
    SpeculativeTrailer,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BookendSpec {
    pub id: RecordId,
    pub basis: Basis,
    pub kind: BookendKind,
    pub from: SessionRevision,
    pub through: SessionRevision,
    pub audience: AudienceScope,
    pub locale: LocaleTag,
    pub policy: ContentReference,
    pub maximum_shots: u32,
    pub maximum_duration_ticks: u64,
    pub maximum_text_bytes: u64,
    pub maximum_asset_bytes: u64,
    pub expires: LogicalTime,
    pub mode: ExecutionMode,
    pub budget_reservation: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FactSelection {
    pub facts: Vec<FactId>,
    pub attributed_claims: Vec<RecordId>,
    pub audience: AudienceScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BookendPlan {
    pub spec: BookendSpec,
    pub selection: FactSelection,
    pub shots: Vec<ShotPlan>,
    pub captions: Vec<String>,
    pub fallback: AssetReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportGrant {
    pub id: RecordId,
    pub bookend: RecordId,
    pub recipients: Vec<MemberId>,
    pub selection: FactSelection,
    pub assets: Vec<AssetReference>,
    pub rights: Vec<RevisionLabel>,
    pub source_revision: SessionRevision,
    pub access_generation: u64,
    pub suppression_generation: u64,
    pub expires: LogicalTime,
    pub revoked: bool,
    pub downloaded_copy_retraction_supported: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CriticalCueEligibility {
    pub id: RecordId,
    pub fact: FactId,
    pub resolution: ResolutionId,
    pub audience: AudienceScope,
    pub ready_assets: Vec<AssetReference>,
    pub policy: ContentReference,
    pub maximum_duration_ticks: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentCandidate {
    pub id: RecordId,
    pub basis: Basis,
    pub generator: RevisionLabel,
    pub model: RevisionLabel,
    pub policy: ContentReference,
    pub template: ContentReference,
    pub source: RuleReference,
    pub origin: FactId,
    pub audience: AudienceScope,
    pub bounded_parameters: Vec<(RevisionLabel, i64)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentValidation {
    StandardCompatible,
    NeedsCustomApproval,
    UnsupportedMechanic,
    SourceGap,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentAdmission {
    pub candidate: RecordId,
    pub result: ContentValidation,
    pub definition: ContentReference,
    pub definition_digest: ContentDigest,
    pub source: RuleReference,
    pub handler: RevisionLabel,
    pub ruleset: RevisionLabel,
    pub approval: Option<MemberId>,
    pub disclosed_to: Vec<MemberId>,
    pub operation: OperationId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreKind {
    DebugFork,
    Disaster,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreOrigin {
    pub kind: RestoreKind,
    pub checkpoint_digest: ContentDigest,
    pub origin: Basis,
    pub process_generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LostGameRange {
    pub from: SessionRevision,
    pub through: SessionRevision,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryState {
    pub origin: Option<RestoreOrigin>,
    pub retired_epochs: Vec<RecoveryEpoch>,
    pub lost_ranges: Vec<LostGameRange>,
    pub suppression_generation: u64,
    pub redacted_records: Vec<RecordId>,
    pub unavailable_sources: Vec<RevisionLabel>,
}
