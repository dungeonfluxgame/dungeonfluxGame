//! Host-to-portal calls and the control listener's authentication (`planning/hosted-placement.md`
//! 2.7, 3.5).
//!
//! - [`PortalCall`]: the closed list of `/internal/placement/<id>/<call>` routes and their paths.
//! - [`HeartbeatReport`] and [`HeartbeatAnswer`]: the heartbeat. Everything the host must learn
//!   travels in the answer, which is authenticated with the control key and echoes the report's
//!   nonce ([`ControlKey::seal_answer`], [`ControlKey::open_answer`]).
//! - [`ControlKey::sign_request`] and [`ControlKey::verify_request`]: `Authorization: HMAC
//!   <ts>.<nonce>.<mac>` on the control listener, 30 s skew, a bounded nonce cache.
//!
//! Bodies of the lifecycle calls (`start_requested`, `ended`, ...) belong to the runner's outbox
//! (S5, S3) and are not declared here.

use std::collections::HashMap;
use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use df_types::OperationId;

use super::descriptor::{CreditSignal, MembershipSnapshot, SafetyProfile};
use super::status::StartPhase;
use super::token::{ControlKey, LinkKey, TokenNonce};
use super::{PlacementId, SecretBuffer, SecretText, WireId, WireIdentity};
use crate::clock::{Clock, InstantClock, MonotonicClock};
use crate::secrets::{hex, parse_hex};

type HmacSha256 = Hmac<Sha256>;

/// The largest clock difference, in seconds, a control request may show.
pub const CONTROL_SKEW_S: u64 = 30;
/// The default capacity of a [`ControlNonceCache`].
pub const CONTROL_NONCE_CAPACITY: usize = 1_024;

/// A call the host makes on the portal socket, the last path segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortalCall {
    /// Lifecycle outbox: a Start was requested.
    StartRequested,
    /// Lifecycle outbox: preparation failed.
    PrepareFailed,
    /// Lifecycle outbox: the run is active.
    Activated,
    /// Lifecycle outbox: the Start was aborted.
    StartAborted,
    /// Lifecycle outbox: the run ended.
    Ended,
    /// Lifecycle outbox: a paid call's result.
    DispatchResult,
    /// Lifecycle outbox: usage.
    Usage,
    /// Ask commerce for a paid-call claim.
    DispatchClaim,
    /// Ask what became of a claim.
    DispatchInspect,
    /// The heartbeat.
    Heartbeat,
}

impl PortalCall {
    /// Every call.
    pub const ALL: [Self; 10] = [
        Self::StartRequested,
        Self::PrepareFailed,
        Self::Activated,
        Self::StartAborted,
        Self::Ended,
        Self::DispatchResult,
        Self::Usage,
        Self::DispatchClaim,
        Self::DispatchInspect,
        Self::Heartbeat,
    ];

    /// The serde name and the path segment.
    pub fn key(self) -> &'static str {
        match self {
            Self::StartRequested => "start_requested",
            Self::PrepareFailed => "prepare_failed",
            Self::Activated => "activated",
            Self::StartAborted => "start_aborted",
            Self::Ended => "ended",
            Self::DispatchResult => "dispatch_result",
            Self::Usage => "usage",
            Self::DispatchClaim => "dispatch_claim",
            Self::DispatchInspect => "dispatch_inspect",
            Self::Heartbeat => "heartbeat",
        }
    }

    /// The call with a serde name.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|call| call.key() == key)
    }

    /// `/internal/placement/<id>/<call>`.
    pub fn path(self, placement: &PlacementId) -> String {
        format!("/internal/placement/{}/{}", placement.to_wire(), self.key())
    }

    /// The call a path names, with its placement; `None` for any other path.
    pub fn from_path(path: &str) -> Option<(PlacementId, Self)> {
        let rest = path.strip_prefix("/internal/placement/")?;
        let (placement, call) = rest.split_once('/')?;
        Some((PlacementId::from_wire(placement)?, Self::from_key(call)?))
    }
}

/// Who is connected to the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Presence {
    /// Whether a display is connected.
    pub tv_connected: bool,
    /// The phones connected.
    pub phones: u16,
}

/// What the host has applied of the portal's last answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedState {
    /// The link generation in force.
    pub link_generation: u64,
    /// The join epoch in force.
    pub join_epoch: u64,
    /// The membership revision in force.
    pub members_revision: u64,
    /// The safety revision in force.
    pub safety_revision: u64,
}

/// The heartbeat request: every second until the fence arrives, then every 15 s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeartbeatReport {
    /// The placement generation.
    pub generation: u64,
    /// Increases on every report.
    pub hb_seq: u64,
    /// The answer must echo it.
    pub nonce: TokenNonce,
    /// Who is connected.
    pub presence: Presence,
    /// The start progress.
    pub start_phase: StartPhase,
    /// The highest outbox sequence the portal acknowledged.
    pub acked_seq: u64,
    /// What the host applied.
    pub applied: AppliedState,
}

/// The link state the portal wants the host to hold.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkState {
    /// The link generation.
    pub link_generation: u64,
    /// The join epoch.
    pub join_epoch: u64,
    /// The key of that generation.
    pub link_key: LinkKey,
}

/// What a drain asks for (6.5); `abandon` has no host drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrainIntent {
    /// A host's End.
    End,
    /// Cancel a lobby.
    Cancel,
    /// Restart the host, staying active.
    Restart,
    /// Release an idle table, staying active.
    Idle,
}

/// A pending drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrainOrder {
    /// The durable intent's id; the host's `ended` echoes it.
    pub intent_id: WireId<OperationId>,
    /// What to do.
    pub intent: DrainIntent,
}

/// The heartbeat answer: all the host learns from the portal. `Debug` prints revisions and counts
/// only (the link key, the join token and the safety text are private).
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeartbeatAnswer {
    /// The report's nonce, echoed.
    pub nonce: TokenNonce,
    /// When the portal issued it; the host accepts it only inside `claim_retry_window`.
    pub issued_at_ms: u64,
    /// The claimed owner fence; absent until the portal claimed one.
    pub fence: Option<u64>,
    /// The owner lease's end.
    pub lease_until_ms: Option<u64>,
    /// The credit signal.
    pub credit: CreditSignal,
    /// The membership snapshot.
    pub members: MembershipSnapshot,
    /// The safety profile.
    pub safety: SafetyProfile,
    /// The link generation, join epoch and key.
    pub links: LinkState,
    /// The join token the TV pulls for its QR.
    pub join_token: Option<SecretText>,
    /// A pending drain.
    pub drain: Option<DrainOrder>,
}

impl fmt::Debug for HeartbeatAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HeartbeatAnswer")
            .field("issued_at_ms", &self.issued_at_ms)
            .field("fence", &self.fence)
            .field("lease_until_ms", &self.lease_until_ms)
            .field("credit", &self.credit)
            .field("members_revision", &self.members.revision)
            .field(
                "members",
                &format_args!("{} entries", self.members.members.len()),
            )
            .field("safety", &self.safety)
            .field("link_generation", &self.links.link_generation)
            .field("join_epoch", &self.links.join_epoch)
            .field("has_join_token", &self.join_token.is_some())
            .field("drain", &self.drain)
            .finish_non_exhaustive()
    }
}

impl HeartbeatAnswer {
    /// Whether the answer was issued no longer ago than `window_ms` and not in the future.
    pub fn is_fresh(&self, now_ms: u64, window_ms: u64) -> bool {
        self.issued_at_ms <= now_ms && now_ms - self.issued_at_ms <= window_ms
    }
}

/// The JSON of a [`HeartbeatAnswer`] as it travels: lowercase hexadecimal of its bytes. Hex has
/// no escapes, so a decoder borrows the text straight from the input and this type decodes it into
/// a [`SecretBuffer`] without any intermediate copy of the credential. Deserialize it from a slice
/// or string (`serde_json::from_slice`, `from_str`); a decoder that cannot borrow (`from_reader`,
/// `from_value`) or a text with escapes is refused. Wiped on drop, no `Clone`, redacted `Debug`.
#[derive(PartialEq, Eq)]
pub struct SealedBody(SecretBuffer);

impl SealedBody {
    /// The JSON bytes (the MAC covers exactly these).
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl PartialEq for SecretBuffer {
    fn eq(&self, other: &Self) -> bool {
        let (left, right) = (self.as_bytes(), other.as_bytes());
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
                == 0
    }
}

impl Eq for SecretBuffer {}

impl fmt::Debug for SealedBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SealedBody(redacted)")
    }
}

impl Serialize for SealedBody {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = SecretText::new(hex(self.0.as_bytes()))
            .ok_or_else(|| serde::ser::Error::custom("an answer body cannot be empty"))?;
        serializer.serialize_str(text.expose())
    }
}

/// The wire form of a hex body. Private: [`SealedAnswer::from_slice`] is the only way in.
struct WireBody(SealedBody);

impl<'de> Deserialize<'de> for WireBody {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = WireBody;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("lowercase hexadecimal text without escapes")
            }

            // The default `visit_str` would put the text in the error; this never does.
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Err(E::custom("the body must be borrowed text"))
            }

            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                text: &'de str,
            ) -> Result<Self::Value, E> {
                let invalid = || E::custom("expected lowercase hexadecimal digits");
                if text.is_empty() || !text.len().is_multiple_of(2) {
                    return Err(invalid());
                }
                let nibble = |byte: u8| match byte {
                    b'0'..=b'9' => Some(byte - b'0'),
                    b'a'..=b'f' => Some(byte - b'a' + 10),
                    _ => None,
                };
                let mut bytes = SecretBuffer::new();
                let (pairs, _) = text.as_bytes().as_chunks::<2>();
                for pair in pairs {
                    let value = (nibble(pair[0]).ok_or_else(invalid)? << 4)
                        | nibble(pair[1]).ok_or_else(invalid)?;
                    std::io::Write::write_all(&mut bytes, &[value]).map_err(|_| invalid())?;
                }
                Ok(WireBody(SealedBody(bytes)))
            }
        }
        deserializer.deserialize_str(Visitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAnswer {
    body: WireBody,
    mac: String,
}

/// A heartbeat answer on the wire: the JSON bytes (as hex) and the MAC over them.
///
/// The body carries the link key and the join token, so it is a [`SealedBody`] (wiped, no
/// `Clone`) and `Debug` prints field names only. It serializes with serde but is read only with
/// [`SealedAnswer::from_slice`], which refuses any input containing a backslash before a decoder
/// can unescape (and so copy) anything, decodes the hex straight from the borrowed input, and
/// reports a typed cause that never contains any of the input.
#[derive(PartialEq, Eq, Serialize)]
pub struct SealedAnswer {
    /// The JSON of a [`HeartbeatAnswer`]; the MAC covers these exact bytes.
    pub body: SealedBody,
    /// 64 lowercase hexadecimal digits.
    pub mac: String,
}

impl SealedAnswer {
    /// An answer around JSON text, for tests and relays; a copy of `json` is made.
    pub fn from_json(json: &str, mac: String) -> Self {
        Self {
            body: SealedBody(SecretBuffer::from_slice(json.as_bytes())),
            mac,
        }
    }

    /// Reads an answer from the bytes the portal sent. Every legitimate answer is hex and field
    /// names, so a backslash anywhere refuses it up front, before any parser could build an
    /// unescaped copy of the credential.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, ControlAuthError> {
        let malformed = || ControlAuthError {
            cause: ControlAuthCause::Malformed,
        };
        if bytes.contains(&b'\\') {
            return Err(malformed());
        }
        let wire: WireAnswer = serde_json::from_slice(bytes).map_err(|_| malformed())?;
        Ok(Self {
            body: wire.body.0,
            mac: wire.mac,
        })
    }
}

impl fmt::Debug for SealedAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedAnswer")
            .field("body", &format_args!("_"))
            .field("mac", &format_args!("_"))
            .finish()
    }
}

/// Why a control request or heartbeat answer is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAuthCause {
    /// The header or answer is not in the documented shape.
    Malformed,
    /// The MAC does not verify.
    BadMac,
    /// The timestamp is more than [`CONTROL_SKEW_S`] from now.
    Skewed,
    /// The timestamp is older than the cache's monotonic estimate of now allows: a request that
    /// old was either already evicted or is a replay revived by a wall-clock correction.
    Stale,
    /// The nonce was already used inside the window.
    Replayed,
    /// The nonce cache holds only live entries and is full; nothing else is admitted.
    CacheFull,
}

/// A refused control request or heartbeat answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlAuthError {
    /// The closed reason.
    pub cause: ControlAuthCause,
}

impl fmt::Display for ControlAuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.cause {
            ControlAuthCause::Malformed => "the authorization is malformed",
            ControlAuthCause::BadMac => "the authorization does not verify",
            ControlAuthCause::Skewed => "the authorization is too old or too new",
            ControlAuthCause::Stale => "the authorization is older than any still tracked",
            ControlAuthCause::Replayed => "the authorization was already used",
            ControlAuthCause::CacheFull => "too many recent authorizations",
        })
    }
}

impl std::error::Error for ControlAuthError {}

/// The parts of a request the MAC covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlRequest<'a> {
    /// The HTTP method, as sent.
    pub method: &'a str,
    /// The request path, as sent.
    pub path: &'a str,
    /// The body; empty for a `GET`.
    pub body: &'a [u8],
}

/// An `Authorization` header value, `HMAC <ts>.<nonce>.<mac>`.
#[derive(Clone, PartialEq, Eq)]
pub struct ControlAuthorization(String);

impl ControlAuthorization {
    /// The header value.
    pub fn as_header_value(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ControlAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ControlAuthorization(redacted)")
    }
}

fn request_mac(
    key: &ControlKey,
    request: &ControlRequest<'_>,
    ts_s: u64,
    nonce: &TokenNonce,
) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key.expose())
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    mac.update(request.method.as_bytes());
    mac.update(&[0]);
    mac.update(request.path.as_bytes());
    mac.update(&[0]);
    mac.update(&Sha256::digest(request.body));
    mac.update(&ts_s.to_be_bytes());
    mac.update(nonce.as_bytes());
    mac
}

fn answer_mac(key: &ControlKey, nonce: &TokenNonce, body: &[u8]) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key.expose())
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    mac.update(b"df heartbeat answer v1");
    mac.update(&[0]);
    mac.update(nonce.as_bytes());
    mac.update(body);
    mac
}

fn mac_bytes(text: &str) -> Option<[u8; 32]> {
    parse_hex::<32>(text)
}

/// The nonces seen inside the skew window, bounded. A nonce is recorded only after its MAC
/// verified, so an unauthenticated caller cannot fill it.
///
/// Entries are not aged by the wall clock. The cache keeps a monotone estimate of "now" in Unix
/// seconds: the receiver time (capped at the request's own timestamp) of the latest admission,
/// advanced by the injected monotonic clock, so a request signed ahead of the receiver never moves
/// it past the receiver. An entry is dropped only when that estimate says it is older than
/// [`CONTROL_SKEW_S`]; a request older than the estimate by more than that is `Stale`.
///
/// The estimate is also capped at the receiver's wall time plus whatever is left of
/// [`CONTROL_SKEW_S`] after the monotonic time since the last admission. After a wall-clock step
/// back the estimate therefore converges to the wall clock within the skew window of the last
/// admission, whatever the size of the step, and control traffic recovers; within that window a
/// request signed before the receiver's present second is refused as `Stale`. The guarantee that
/// a correction cannot revive an evicted request holds for steps up to the skew; after a larger
/// step, a request that is again within the skew of the wall clock cannot be told from a fresh
/// one once its entry has aged out.
pub struct ControlNonceCache {
    capacity: usize,
    seen: HashMap<[u8; 16], u64>,
    /// The estimate's anchor: a timestamp and the monotonic reading when it was set.
    anchor: Option<(u64, u64)>,
    clock: Box<dyn MonotonicClock>,
}

impl fmt::Debug for ControlNonceCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ControlNonceCache")
            .field("capacity", &self.capacity)
            .field("entries", &self.seen.len())
            .finish()
    }
}

impl ControlNonceCache {
    /// An empty cache that holds at most `capacity` live nonces, aged by `clock`.
    pub fn new(capacity: usize, clock: Box<dyn MonotonicClock>) -> Self {
        Self {
            capacity,
            seen: HashMap::new(),
            anchor: None,
            clock,
        }
    }

    /// The estimate of now, capped by the receiver's wall time and what is left of the skew.
    fn estimate_s(&self, mono_ms: u64, now_s: u64) -> Option<u64> {
        let (ts_s, anchored_ms) = self.anchor?;
        let elapsed_ms = mono_ms.saturating_sub(anchored_ms);
        let estimate = ts_s.saturating_add(elapsed_ms / 1_000);
        let allowance = CONTROL_SKEW_S.saturating_sub(elapsed_ms / 1_000);
        Some(estimate.min(now_s.saturating_add(allowance)))
    }

    fn admit(&mut self, nonce: &TokenNonce, ts_s: u64, now_s: u64) -> Result<(), ControlAuthCause> {
        let mono_ms = self.clock.elapsed_ms();
        let estimate = self.estimate_s(mono_ms, now_s);
        if let Some(estimate) = estimate {
            if ts_s.saturating_add(CONTROL_SKEW_S) < estimate {
                return Err(ControlAuthCause::Stale);
            }
            self.seen
                .retain(|_, seen_ts| seen_ts.saturating_add(CONTROL_SKEW_S) >= estimate);
        }
        if self.seen.contains_key(nonce.as_bytes()) {
            return Err(ControlAuthCause::Replayed);
        }
        if self.seen.len() >= self.capacity {
            return Err(ControlAuthCause::CacheFull);
        }
        self.seen.insert(*nonce.as_bytes(), ts_s);
        // The estimate follows the receiver's own time, never a timestamp from the future, and
        // is re-anchored at its capped value so that the cap's allowance keeps shrinking.
        let anchored = ts_s.min(now_s).max(estimate.unwrap_or(0));
        self.anchor = Some((anchored, mono_ms));
        Ok(())
    }
}

impl Default for ControlNonceCache {
    /// [`CONTROL_NONCE_CAPACITY`] entries aged by the operating system's monotonic clock.
    fn default() -> Self {
        Self::new(CONTROL_NONCE_CAPACITY, Box::new(InstantClock::new()))
    }
}

impl ControlKey {
    /// Authorizes a request: `mac = HMAC-SHA-256(control_key, method || 0x00 || path || 0x00 ||
    /// SHA-256(body) || ts || nonce)`, `ts` and `nonce` as fixed-width bytes. The separators and
    /// fixed widths make the input unambiguous (the design text lists the same fields).
    pub fn sign_request(
        &self,
        request: &ControlRequest<'_>,
        ts_s: u64,
        nonce: &TokenNonce,
    ) -> ControlAuthorization {
        let mac: [u8; 32] = request_mac(self, request, ts_s, nonce)
            .finalize()
            .into_bytes()
            .into();
        ControlAuthorization(format!(
            "HMAC {ts_s}.{}.{}",
            hex(nonce.as_bytes()),
            hex(&mac)
        ))
    }

    /// Checks a request's `Authorization` header value: shape, MAC (constant time), skew, then
    /// replay (recorded only now).
    pub fn verify_request(
        &self,
        header: &str,
        request: &ControlRequest<'_>,
        clock: &dyn Clock,
        cache: &mut ControlNonceCache,
    ) -> Result<(), ControlAuthError> {
        let fail = |cause| Err(ControlAuthError { cause });
        let Some(rest) = header.strip_prefix("HMAC ") else {
            return fail(ControlAuthCause::Malformed);
        };
        let Some((ts, rest)) = rest.split_once('.') else {
            return fail(ControlAuthCause::Malformed);
        };
        let Some((nonce, mac)) = rest.split_once('.') else {
            return fail(ControlAuthCause::Malformed);
        };
        if mac.contains('.') {
            return fail(ControlAuthCause::Malformed);
        }
        let is_canonical_ts = !ts.is_empty()
            && ts.bytes().all(|byte| byte.is_ascii_digit())
            && (ts.len() == 1 || !ts.starts_with('0'));
        let Some(ts_s) = is_canonical_ts.then(|| ts.parse::<u64>().ok()).flatten() else {
            return fail(ControlAuthCause::Malformed);
        };
        let Some(nonce_array) = parse_hex::<16>(nonce) else {
            return fail(ControlAuthCause::Malformed);
        };
        let Some(mac) = mac_bytes(mac) else {
            return fail(ControlAuthCause::Malformed);
        };
        let nonce = TokenNonce::from_bytes(nonce_array);
        if request_mac(self, request, ts_s, &nonce)
            .verify_slice(&mac)
            .is_err()
        {
            return fail(ControlAuthCause::BadMac);
        }
        let now_s = clock.now_ms() / 1_000;
        if now_s.abs_diff(ts_s) > CONTROL_SKEW_S {
            return fail(ControlAuthCause::Skewed);
        }
        cache.admit(&nonce, ts_s, now_s).or_else(fail)
    }

    /// Seals an answer to the report that carried `report_nonce`.
    pub fn seal_answer(&self, answer: &HeartbeatAnswer) -> Result<SealedAnswer, ControlAuthError> {
        let fail = || ControlAuthError {
            cause: ControlAuthCause::Malformed,
        };
        let mut buffer = SecretBuffer::new();
        serde_json::to_writer(&mut buffer, answer).map_err(|_| fail())?;
        let mac: [u8; 32] = answer_mac(self, &answer.nonce, buffer.as_bytes())
            .finalize()
            .into_bytes()
            .into();
        Ok(SealedAnswer {
            body: SealedBody(buffer),
            mac: hex(&mac),
        })
    }

    /// Opens an answer: the MAC over the exact body text and `report_nonce` first (an answer to
    /// another report fails it), then the schema. Freshness is [`HeartbeatAnswer::is_fresh`].
    pub fn open_answer(
        &self,
        report_nonce: &TokenNonce,
        sealed: &SealedAnswer,
    ) -> Result<HeartbeatAnswer, ControlAuthError> {
        let fail = |cause| ControlAuthError { cause };
        let mac = mac_bytes(&sealed.mac).ok_or(fail(ControlAuthCause::Malformed))?;
        if answer_mac(self, report_nonce, sealed.body.as_bytes())
            .verify_slice(&mac)
            .is_err()
        {
            return Err(fail(ControlAuthCause::BadMac));
        }
        let answer: HeartbeatAnswer = serde_json::from_slice(sealed.body.as_bytes())
            .map_err(|_| fail(ControlAuthCause::Malformed))?;
        Ok(answer)
    }
}
