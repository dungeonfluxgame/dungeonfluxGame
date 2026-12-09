//! The start descriptor (`planning/hosted-placement.md` 2.3): one JSON frame of at most 64 KiB on
//! the placed host's stdin. Nothing secret reaches argv, the environment, a file or a log, so
//! every secret field is a zeroizing type and the descriptor's `Debug` prints field names only.
//!
//! The host reads it with [`StartDescriptor::from_frame`], which checks the size, the schema
//! (`deny_unknown_fields` everywhere), the version, that the frame's `placement_id` and
//! `generation` equal the `--expect-placement` argument, and the shape of what the host will rely
//! on. Every refusal maps to a [`StartExit`] through [`DescriptorError::exit`].

use std::fmt;

use serde::{Deserialize, Serialize};

use df_types::{CampaignId, MemberId, OperationId, SessionId, TenantId};

use super::status::{EndCause, StartExit};
use super::token::{CallbackToken, ControlKey, EdgeToken, LinkKey};
use super::{PlacementId, SecretBuffer, SecretText, WireId};

/// The one descriptor version this module reads and writes.
pub const DESCRIPTOR_VERSION: u8 = 1;
/// The most bytes a frame may hold.
pub const MAXIMUM_FRAME_BYTES: usize = 64 * 1024;
/// The most bytes the `providers` section may serialize to.
pub const MAXIMUM_PROVIDER_BYTES: usize = 8 * 1024;
/// The longest `trace_parent` accepted (a W3C `traceparent` is 55 characters).
pub const MAXIMUM_TRACE_PARENT_CHARS: usize = 128;

/// The portal's view of the session when it placed the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    /// Session zero.
    Lobby,
    /// A Start is being prepared.
    Preparing,
    /// The run is live.
    Active,
    /// The session is over.
    Ended,
}

/// The adventure the table plays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdventureRef {
    /// The catalog id.
    pub catalog_id: String,
    /// The pinned content revision.
    pub content_revision: String,
}

/// The Start grant the portal holds for this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum GrantState {
    /// No Start decision exists.
    None {},
    /// The portal granted the Start; the host has not yet reported `activated`.
    Granted {
        /// The grant's operation.
        id: WireId<OperationId>,
    },
    /// The Start was activated.
    Activated {
        /// The grant's operation.
        id: WireId<OperationId>,
    },
    /// The Start was aborted.
    Aborted {
        /// The grant's operation.
        id: WireId<OperationId>,
    },
}

/// An earlier session whose head the portal ended; the runner commits its `Ended` first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadSession {
    /// The earlier session.
    pub session: WireId<SessionId>,
    /// The phase it was in.
    pub phase: SessionPhase,
    /// Why the portal ended it.
    pub cause: Option<EndCause>,
}

/// The party as the portal knows it: a revision and the members seated or allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembershipSnapshot {
    /// Increases on every change.
    pub revision: u64,
    /// The members a seat grant is honoured for.
    pub members: Vec<WireId<MemberId>>,
}

/// The portal's credit signal; `spent` pauses play with cause `Credit`, `low` only warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditSignal {
    /// Enough credit.
    Ok,
    /// Running low; warns the host.
    Low,
    /// Spent; play pauses.
    Spent,
}

/// The table's safety profile (`in-host-runner.md` A5). Lines and veils can carry what players
/// added privately, so `Debug` prints their counts only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyProfile {
    /// Increases on every change.
    pub revision: u64,
    /// Content the table will not play.
    pub lines: Vec<String>,
    /// Content the table plays off-screen.
    pub veils: Vec<String>,
}

impl fmt::Debug for SafetyProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SafetyProfile")
            .field("revision", &self.revision)
            .field("lines", &format_args!("{} entries", self.lines.len()))
            .field("veils", &format_args!("{} entries", self.veils.len()))
            .finish()
    }
}

/// A service a provider supplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCapability {
    /// Text and Jev.
    Text,
    /// Pictures.
    Image,
    /// Voices.
    Voice,
    /// Music.
    Music,
    /// Speech to text.
    Speech,
}

impl ProviderCapability {
    /// The serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Voice => "voice",
            Self::Music => "music",
            Self::Speech => "speech",
        }
    }
}

/// The provider and model chosen for one capability, by configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderChoice {
    /// What it supplies.
    pub capability: ProviderCapability,
    /// The provider's config name.
    pub provider: String,
    /// The model's config name.
    pub model: String,
}

/// A provider's key, held in memory only (5.1).
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderKey {
    /// The provider's config name.
    pub provider: String,
    /// The key.
    pub key: SecretText,
}

/// The providers the table uses and their keys; at most [`MAXIMUM_PROVIDER_BYTES`] serialized.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderGrant {
    /// The choice per capability.
    pub selection: Vec<ProviderChoice>,
    /// The keys of the chosen providers.
    pub keys: Vec<ProviderKey>,
}

/// The durations and counts the host enforces, from the portal's configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescriptorLimits {
    /// Pending guest admissions at once.
    pub max_pending_admissions: u16,
    /// Silence from the portal after which signed-in seats pause.
    pub member_lease_ms: u64,
    /// How old an answer's `issued_at` may be.
    pub claim_retry_window_ms: u64,
    /// The heartbeat interval once the fence arrived.
    pub heartbeat_interval_ms: u64,
    /// The host fences itself this long before `lease_until`.
    pub lease_safety_margin_ms: u64,
}

/// The frame the placer writes to the host's stdin.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartDescriptor {
    /// Must be [`DESCRIPTOR_VERSION`].
    pub version: u8,
    /// The placement the host is started for.
    pub placement_id: WireId<PlacementId>,
    /// The placement generation.
    pub generation: u64,
    /// The placer's epoch when it wrote the frame.
    pub placer_epoch: u64,
    /// The session.
    pub session: WireId<SessionId>,
    /// The campaign.
    pub campaign: WireId<CampaignId>,
    /// The tenant.
    pub tenant: WireId<TenantId>,
    /// The portal's view of the session.
    pub session_phase: SessionPhase,
    /// The adventure.
    pub adventure: AdventureRef,
    /// The Start grant.
    pub grant: GrantState,
    /// An earlier session's head to end first.
    pub head_session: Option<HeadSession>,
    /// The host's member.
    pub host_member: WireId<MemberId>,
    /// The most seats (#1849).
    pub max_seats: u8,
    /// This table's origin, `https://<session>.<table_domain>`; every link the host writes is
    /// built from it.
    pub public_origin: String,
    /// Signs link tokens.
    pub link_key: LinkKey,
    /// The link generation of `link_key`.
    pub link_generation: u64,
    /// The current join epoch.
    pub join_epoch: u64,
    /// Signs control requests and the heartbeat answer.
    pub control_key: ControlKey,
    /// The edge's identity header value.
    pub edge_token: EdgeToken,
    /// The host's bearer on the portal socket.
    pub callback_token: CallbackToken,
    /// The party.
    pub members: MembershipSnapshot,
    /// The credit signal.
    pub credit: CreditSignal,
    /// The safety profile.
    pub safety: SafetyProfile,
    /// The providers and keys.
    pub providers: ProviderGrant,
    /// The enforced limits.
    pub limits: DescriptorLimits,
    /// The portal's W3C trace context.
    pub trace_parent: Option<String>,
}

/// The placement an argument (`--expect-placement`) says this host is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpectedPlacement {
    /// The placement id.
    pub placement_id: PlacementId,
    /// The generation.
    pub generation: u64,
}

/// Why a frame is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorCause {
    /// The frame is over [`MAXIMUM_FRAME_BYTES`].
    TooLarge,
    /// Not valid JSON of this schema (an unknown field included). Carries no text of the frame.
    Malformed,
    /// A version other than [`DESCRIPTOR_VERSION`].
    UnsupportedVersion,
    /// The frame's placement or generation is not the one the arguments name.
    PlacementMismatch,
    /// `providers` serializes to more than [`MAXIMUM_PROVIDER_BYTES`].
    ProvidersTooLarge,
    /// The text capability has no chosen provider or no key (exit 65); other media without a key
    /// are only unavailable.
    ProviderKeyMissing,
    /// A capability is chosen twice or a provider is keyed twice.
    ProviderConflict,
    /// `public_origin` is not `scheme://host[:port]`.
    InvalidOrigin,
    /// `max_seats` is zero.
    NoSeats,
    /// `trace_parent` is over [`MAXIMUM_TRACE_PARENT_CHARS`].
    InvalidTraceParent,
}

/// A refused frame. Never carries any part of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorError {
    /// The closed reason.
    pub cause: DescriptorCause,
}

impl DescriptorError {
    /// The exit the host stops with.
    pub fn exit(&self) -> StartExit {
        match self.cause {
            DescriptorCause::ProviderKeyMissing => StartExit::ProviderKeyMissing,
            _ => StartExit::DescriptorRejected,
        }
    }
}

impl fmt::Display for DescriptorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.cause {
            DescriptorCause::TooLarge => "the start frame is too large",
            DescriptorCause::Malformed => "the start frame is not a valid descriptor",
            DescriptorCause::UnsupportedVersion => "the start frame version is not supported",
            DescriptorCause::PlacementMismatch => "the start frame is for another placement",
            DescriptorCause::ProvidersTooLarge => "the provider section is too large",
            DescriptorCause::ProviderKeyMissing => "the text provider has no key",
            DescriptorCause::ProviderConflict => "a provider choice or key is given twice",
            DescriptorCause::InvalidOrigin => "the public origin is not an origin",
            DescriptorCause::NoSeats => "the table has no seats",
            DescriptorCause::InvalidTraceParent => "the trace parent is too long",
        })
    }
}

impl std::error::Error for DescriptorError {}

/// Every field name, in declaration order, for `Debug`.
const FIELD_NAMES: [&str; 25] = [
    "version",
    "placement_id",
    "generation",
    "placer_epoch",
    "session",
    "campaign",
    "tenant",
    "session_phase",
    "adventure",
    "grant",
    "head_session",
    "host_member",
    "max_seats",
    "public_origin",
    "link_key",
    "link_generation",
    "join_epoch",
    "control_key",
    "edge_token",
    "callback_token",
    "members",
    "credit",
    "safety",
    "providers",
    "limits",
];

struct Elided;

impl fmt::Debug for Elided {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("_")
    }
}

impl fmt::Debug for StartDescriptor {
    /// Field names only: no value of the descriptor is ever printed.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = formatter.debug_struct("StartDescriptor");
        for name in FIELD_NAMES {
            shown.field(name, &Elided);
        }
        shown.field("trace_parent", &Elided).finish()
    }
}

/// The longest DNS label and host name, in bytes.
const MAXIMUM_LABEL_BYTES: usize = 63;
const MAXIMUM_HOST_BYTES: usize = 253;

/// An origin is `http|https://host[:port]`. The host is a DNS name (dot-separated labels of
/// letters, digits and inner hyphens, each at most 63 bytes, at most 253 in all) or, when its last
/// label is all digits, a valid IPv4 address. The port, if present, is 1 to 65535 with no leading
/// zero. Nothing may follow.
fn is_origin(text: &str) -> bool {
    let Some((scheme, authority)) = text.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= MAXIMUM_LABEL_BYTES
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let port_ok = port.is_none_or(|port| {
        !port.starts_with('0')
            && port.parse::<u16>().is_ok()
            && port.bytes().all(|byte| byte.is_ascii_digit())
    });
    // WHATWG URL "ends in a number": a last label of digits only, or `0x`/`0X` and hex digits
    // (possibly none), makes the host an IPv4 address to a browser, which rewrites or rejects it.
    // Only an exact dotted-decimal IPv4 spelling is acceptable then.
    let numeric = host.rsplit('.').next().is_some_and(|last| {
        let hex_form = last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
        (!last.is_empty() && last.bytes().all(|byte| byte.is_ascii_digit())) || hex_form
    });
    host.len() <= MAXIMUM_HOST_BYTES
        && host.split('.').all(label)
        && (!numeric || host.parse::<std::net::Ipv4Addr>().is_ok())
        && port_ok
}

impl StartDescriptor {
    /// Reads and checks a stdin frame for the placement the arguments name.
    pub fn from_frame(frame: &[u8], expected: &ExpectedPlacement) -> Result<Self, DescriptorError> {
        let refuse = |cause| Err(DescriptorError { cause });
        if frame.len() > MAXIMUM_FRAME_BYTES {
            return refuse(DescriptorCause::TooLarge);
        }
        let Ok(descriptor) = serde_json::from_slice::<Self>(frame) else {
            return refuse(DescriptorCause::Malformed);
        };
        descriptor.check()?;
        if descriptor.placement_id.0 != expected.placement_id
            || descriptor.generation != expected.generation
        {
            return refuse(DescriptorCause::PlacementMismatch);
        }
        Ok(descriptor)
    }

    /// Writes the frame; refuses exactly what [`Self::from_frame`] would refuse of the same
    /// descriptor (version, shape, providers, size), so no frame is emitted that its reader
    /// rejects. The bytes hold secrets and are wiped on drop and on growth.
    pub fn to_frame(&self) -> Result<SecretBuffer, DescriptorError> {
        self.check()?;
        let mut buffer = SecretBuffer::with_limit(MAXIMUM_FRAME_BYTES);
        match serde_json::to_writer(&mut buffer, self) {
            Ok(()) => Ok(buffer),
            Err(_) if buffer.overflowed() => Err(DescriptorError {
                cause: DescriptorCause::TooLarge,
            }),
            Err(_) => Err(DescriptorError {
                cause: DescriptorCause::Malformed,
            }),
        }
    }

    fn check(&self) -> Result<(), DescriptorError> {
        let refuse = |cause| Err(DescriptorError { cause });
        if self.version != DESCRIPTOR_VERSION {
            return refuse(DescriptorCause::UnsupportedVersion);
        }
        if !is_origin(&self.public_origin) {
            return refuse(DescriptorCause::InvalidOrigin);
        }
        if self.max_seats == 0 {
            return refuse(DescriptorCause::NoSeats);
        }
        if self
            .trace_parent
            .as_ref()
            .is_some_and(|text| text.len() > MAXIMUM_TRACE_PARENT_CHARS)
        {
            return refuse(DescriptorCause::InvalidTraceParent);
        }
        let mut providers = SecretBuffer::with_limit(MAXIMUM_PROVIDER_BYTES);
        if serde_json::to_writer(&mut providers, &self.providers).is_err() {
            return refuse(if providers.overflowed() {
                DescriptorCause::ProvidersTooLarge
            } else {
                DescriptorCause::Malformed
            });
        }
        self.providers.check()
    }
}

impl ProviderGrant {
    /// The key of the provider chosen for `capability`; `None` when nothing is chosen or the
    /// chosen provider has no key, which makes that medium unavailable (5.1, #1867).
    pub fn key_for(&self, capability: ProviderCapability) -> Option<&SecretText> {
        let choice = self
            .selection
            .iter()
            .find(|choice| choice.capability == capability)?;
        self.keys
            .iter()
            .find(|key| key.provider == choice.provider)
            .map(|key| &key.key)
    }

    /// 5.1: the text capability is required, with a key (exit 65 otherwise); every other medium
    /// without a key is only unavailable. A capability chosen twice or a provider keyed twice is
    /// ambiguous and refuses the whole frame.
    fn check(&self) -> Result<(), DescriptorError> {
        let refuse = |cause| Err(DescriptorError { cause });
        let repeats = |seen: &mut Vec<String>, name: String| {
            let repeated = seen.contains(&name);
            seen.push(name);
            repeated
        };
        let mut capabilities = Vec::new();
        let mut providers = Vec::new();
        if self
            .selection
            .iter()
            .any(|choice| repeats(&mut capabilities, choice.capability.key().to_owned()))
            || self
                .keys
                .iter()
                .any(|key| repeats(&mut providers, key.provider.clone()))
        {
            return refuse(DescriptorCause::ProviderConflict);
        }
        if self.key_for(ProviderCapability::Text).is_none() {
            return refuse(DescriptorCause::ProviderKeyMissing);
        }
        Ok(())
    }
}
