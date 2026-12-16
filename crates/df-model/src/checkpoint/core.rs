use df_types::{
    BuildIdentity, IdentityError, MemberId, OperationId, RevisionLabel, RunId, SessionId,
    SessionRevision,
};

use super::media::AssetReference;

/// Current domain schema. The persistence owner separately versions its codec.
pub const CHECKPOINT_SCHEMA: u16 = 2;

/// Supplied identities bind records; none grants membership, restore, or source access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Basis {
    pub session: SessionId,
    pub run: RunId,
    pub revision: SessionRevision,
}

// New semantic roles reuse the canonical nonzero-byte validator, without cross-role conversion.
macro_rules! identity {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(OperationId);
        impl $name {
            pub fn from_bytes(bytes: &[u8]) -> Result<Self, IdentityError> {
                OperationId::from_bytes(bytes).map(Self)
            }
            pub fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }
        }
    )+};
}
identity!(
    EntityId,
    FactId,
    ResolutionId,
    WindowId,
    JobId,
    TimerId,
    EffectId,
    RecordId
);

/// Digest bytes supplied by the trusted boundary. Possession grants no rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentDigest(pub [u8; 32]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RulesMode {
    Standard2024,
    DisclosedCustom,
}

/// Exact source/data/handler identity, never a mutable current-catalog pointer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RulesPins {
    pub mode: RulesMode,
    pub ruleset: RevisionLabel,
    pub catalog: RevisionLabel,
    pub catalog_digest: ContentDigest,
    pub source_manifest: RevisionLabel,
    pub source_manifest_digest: ContentDigest,
    pub handler: RevisionLabel,
    pub handler_digest: ContentDigest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentPins {
    pub content: RevisionLabel,
    pub content_digest: ContentDigest,
    pub package: RevisionLabel,
    pub package_digest: ContentDigest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckpointPins {
    pub rules: RulesPins,
    pub content: ContentPins,
    pub build: BuildIdentity,
}

/// A source clause locator. Catalog pin equality alone is not source qualification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuleReference {
    pub catalog: RevisionLabel,
    pub source: RevisionLabel,
    pub entry: RevisionLabel,
    pub clause: RevisionLabel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentReference {
    pub package: RevisionLabel,
    pub entry: RevisionLabel,
}

/// Trusted already-admitted reference inventory; checkpoint bytes cannot admit sources.
#[derive(Clone, Copy)]
pub struct ReferenceInventory<'a> {
    pub rules: &'a [RuleReference],
    pub content: &'a [ContentReference],
    pub resources: &'a [ResourceConstraint],
    pub assets: &'a [AssetReference],
}

/// Trusted source-validated current resource bounds supplied by the rules owner.
/// The checkpoint cannot raise its own cap by editing persisted interval fields.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceConstraint {
    pub owner: EntityId,
    pub resource: RevisionLabel,
    pub minimum: i64,
    pub maximum: i64,
    pub source: RuleReference,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionMode {
    Live,
    PreparedOnly,
    Replay,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogicalTime {
    pub ticks: u64,
    pub ticks_per_second: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AudienceScope {
    Shared,
    Members(Vec<MemberId>),
    Host,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MembershipLink {
    pub member: MemberId,
    pub character: Option<EntityId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Position {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckpointError {
    UnsupportedSchema,
    WrongSession,
    WrongRun,
    StaleBasis,
    RulesMismatch,
    ContentMismatch,
    BuildMismatch,
    InvalidReference,
    DuplicateIdentity,
    InvalidResource,
    InvalidTime,
    InvalidDraw,
    InvalidOrder,
    InvalidContinuation,
    InvalidIntent,
    Capacity,
    RedactedCheckpoint,
    UnavailableCheckpoint,
}

/// Caller-admitted bounds are explicit, positive and checked before structural traversal.
/// Device/load qualification must freeze actual production values; this API supplies no defaults.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckpointLimits {
    pub maximum_records: usize,
    pub maximum_text_bytes: usize,
    pub maximum_total_text_bytes: usize,
    pub maximum_retained_bytes: usize,
}
