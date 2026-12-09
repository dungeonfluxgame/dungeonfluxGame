//! Derived keys and the link token (`planning/hosted-placement.md` 3.1, 3.2).
//!
//! `v1.<role>.<session>.<link_generation>.<epoch>.<expires_s>.<nonce>.<member_or_zero>.<mac>` with
//! `mac = HMAC-SHA-256(link_key, every preceding character)`. The role is a signed field; `epoch`
//! is the `join_epoch` for the `join` role and `0` otherwise, so a new guest invite never touches
//! the TV or a seated phone. Verification checks the MAC first, in constant time, then session,
//! generation, role, join epoch, expiry and the spent-nonce book, and names the first failure.
//!
//! Persistence of spent nonces and display issuance is the host's (H3); this module only asks the
//! book through [`SpentNonces`].

use std::fmt::{self, Write as _};

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use df_types::{MemberId, SessionId};

use super::{PlacementId, secret_32};
use crate::clock::Clock;
use crate::secrets::{RandomUnavailable, hex, parse_hex, push_hex, random_bytes};

type HmacSha256 = Hmac<Sha256>;

/// The token format version this module reads and writes.
pub const TOKEN_VERSION: &str = "v1";

/// Salt of the key extraction; changing it changes every derived key.
const DERIVATION_SALT: &[u8] = b"df-table-link v1";

secret_32!(
    /// The one root secret every table credential is derived from. Held by the portal; never
    /// reaches a host.
    KeyRoot
);
secret_32!(
    /// Signs link tokens of one session and link generation. Held by the portal and the host.
    LinkKey
);
secret_32!(
    /// Signs the control listener's requests and the heartbeat answer of one placement.
    ControlKey
);
secret_32!(
    /// The edge's identity header value (`X-DF-Edge`) for one placement.
    EdgeToken
);
secret_32!(
    /// The host's bearer on the portal socket for one placement.
    CallbackToken
);

/// HKDF-SHA-256 (RFC 5869) with one 32-byte output block: extract with the fixed salt, expand
/// with `info || 0x01`.
fn derive(root: &KeyRoot, info: &[u8]) -> [u8; 32] {
    let mut extract = <HmacSha256 as KeyInit>::new_from_slice(DERIVATION_SALT)
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    extract.update(root.expose());
    let pseudo_random_key: Zeroizing<[u8; 32]> =
        Zeroizing::new(extract.finalize().into_bytes().into());
    let mut expand = <HmacSha256 as KeyInit>::new_from_slice(&*pseudo_random_key)
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    expand.update(info);
    expand.update(&[1]);
    expand.finalize().into_bytes().into()
}

/// The derivation input: a length-prefixed label, then fixed-width fields, so no two labels or
/// field lists can produce the same bytes.
fn derive_for(root: &KeyRoot, label: &str, identity: &[u8; 16], generation: u64) -> [u8; 32] {
    let mut info = [0_u8; 64];
    let len = label.len() + 25;
    // Labels are short constants of this module.
    info[0] = u8::try_from(label.len()).unwrap_or(u8::MAX);
    info[1..1 + label.len()].copy_from_slice(label.as_bytes());
    info[1 + label.len()..17 + label.len()].copy_from_slice(identity);
    info[17 + label.len()..len].copy_from_slice(&generation.to_be_bytes());
    derive(root, &info[..len])
}

impl KeyRoot {
    /// A fresh root from the operating system's random source.
    pub fn generate() -> Result<Self, RandomUnavailable> {
        random_bytes::<32>().map(Self::from_bytes)
    }

    /// `HKDF(root, "df-link" || session || link_generation)`: per session and generation, so a
    /// display credential, a seat grant and every seat key survive a wake or re-placement.
    pub fn link_key(&self, session: &SessionId, link_generation: u64) -> LinkKey {
        LinkKey::from_bytes(derive_for(
            self,
            "df-link",
            session.as_bytes(),
            link_generation,
        ))
    }

    /// The control key of one placement generation.
    pub fn control_key(&self, placement: &PlacementId, generation: u64) -> ControlKey {
        ControlKey::from_bytes(derive_for(
            self,
            "df-control",
            placement.as_bytes(),
            generation,
        ))
    }

    /// The edge token of one placement generation.
    pub fn edge_token(&self, placement: &PlacementId, generation: u64) -> EdgeToken {
        EdgeToken::from_bytes(derive_for(
            self,
            "df-edge",
            placement.as_bytes(),
            generation,
        ))
    }

    /// The callback bearer of one placement generation.
    pub fn callback_token(&self, placement: &PlacementId, generation: u64) -> CallbackToken {
        CallbackToken::from_bytes(derive_for(
            self,
            "df-callback",
            placement.as_bytes(),
            generation,
        ))
    }
}

/// What a token is for (3.1). It is a signed field of the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkRole {
    /// The TV's `/tv?k=` bootstrap.
    DisplayBoot,
    /// The TV page's credential.
    Display,
    /// A guest's invite (the QR).
    Join,
    /// A signed-in member's seat grant; bound to one member.
    Seat,
    /// The portal's edge and route check.
    Probe,
}

impl LinkRole {
    /// Every role.
    pub const ALL: [Self; 5] = [
        Self::DisplayBoot,
        Self::Display,
        Self::Join,
        Self::Seat,
        Self::Probe,
    ];

    /// The token text of the role.
    pub fn key(self) -> &'static str {
        match self {
            Self::DisplayBoot => "display_boot",
            Self::Display => "display",
            Self::Join => "join",
            Self::Seat => "seat",
            Self::Probe => "probe",
        }
    }

    /// The role of a token text.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.key() == key)
    }

    /// The lifetime the owner settled for the role (3.1), in seconds.
    pub fn default_lifetime_s(self) -> u64 {
        match self {
            Self::DisplayBoot => 5 * 60,
            Self::Display => 12 * 3_600,
            Self::Join => 2 * 3_600,
            Self::Seat => 10 * 60,
            Self::Probe => 60,
        }
    }
}

/// A 128-bit token nonce; the unit of single use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenNonce([u8; 16]);

impl TokenNonce {
    /// A fresh random nonce.
    pub fn generate() -> Result<Self, RandomUnavailable> {
        random_bytes::<16>().map(Self)
    }

    /// A nonce of known bytes (tests, replay of a stored one).
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The nonce's bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl serde::Serialize for TokenNonce {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex(&self.0))
    }
}

impl<'de> serde::Deserialize<'de> for TokenNonce {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(deserializer)?;
        fixed_hex::<16>(&text).map(Self).ok_or_else(|| {
            <D::Error as serde::de::Error>::custom("expected 32 lowercase hexadecimal digits")
        })
    }
}

/// The signed fields of a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenClaims {
    /// What the token is for.
    pub role: LinkRole,
    /// The session it opens.
    pub session: SessionId,
    /// The link generation of the key that signed it.
    pub link_generation: u64,
    /// The `join_epoch` for [`LinkRole::Join`], `0` for every other role.
    pub epoch: u64,
    /// The first second (Unix epoch) at which the token no longer verifies.
    pub expires_s: u64,
    /// The token's single-use identity.
    pub nonce: TokenNonce,
    /// The member a [`LinkRole::Seat`] grant is bound to; `None` for every other role.
    pub member: Option<MemberId>,
}

/// Why claims cannot be signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueCause {
    /// A non-join role carried a nonzero epoch.
    EpochOnNonJoin,
    /// A seat grant named no member.
    MemberMissing,
    /// A role other than the seat grant named a member.
    MemberNotAllowed,
}

/// Claims that cannot become a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenIssueError {
    /// The closed reason.
    pub cause: IssueCause,
}

impl fmt::Display for TokenIssueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.cause {
            IssueCause::EpochOnNonJoin => "only a join token carries an epoch",
            IssueCause::MemberMissing => "a seat grant must name its member",
            IssueCause::MemberNotAllowed => "only a seat grant names a member",
        })
    }
}

impl std::error::Error for TokenIssueError {}

/// Why a token is refused. The first failing check in this order names the cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenCause {
    /// Not nine dot-separated canonical fields, or a field of the wrong shape.
    Malformed,
    /// The first field is not [`TOKEN_VERSION`].
    UnknownVersion,
    /// The MAC does not verify under the key.
    BadMac,
    /// Signed for another session.
    WrongSession,
    /// Signed under another link generation (after "Reset all access").
    WrongGeneration,
    /// A different role than the route accepts.
    WrongRole,
    /// A join token of another `join_epoch` (after "New join link").
    StaleJoinEpoch,
    /// At or past `expires_s`.
    Expired,
    /// The single-use nonce was already redeemed.
    Spent,
}

/// A refused token. Carries no part of the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenError {
    /// The closed reason.
    pub cause: TokenCause,
}

impl fmt::Display for TokenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.cause {
            TokenCause::Malformed => "the token is malformed",
            TokenCause::UnknownVersion => "the token version is unknown",
            TokenCause::BadMac => "the token signature does not verify",
            TokenCause::WrongSession => "the token is for another session",
            TokenCause::WrongGeneration => "the token is from an older link generation",
            TokenCause::WrongRole => "the token is for another purpose",
            TokenCause::StaleJoinEpoch => "the join link was replaced",
            TokenCause::Expired => "the token has expired",
            TokenCause::Spent => "the token was already used",
        })
    }
}

impl std::error::Error for TokenError {}

/// What the route requires of a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenExpectation {
    /// The session this host serves.
    pub session: SessionId,
    /// The host's current link generation.
    pub link_generation: u64,
    /// The host's current join epoch (compared only for [`LinkRole::Join`]).
    pub join_epoch: u64,
    /// The one role this route accepts.
    pub role: LinkRole,
}

/// The persisted book of redeemed single-use nonces (H3 implements it over the campaign root).
pub trait SpentNonces {
    /// Whether `nonce` was already redeemed.
    fn is_spent(&self, nonce: &TokenNonce) -> bool;
}

/// A signed token's text. A bearer secret: redacted `Debug`, wiped on drop.
pub struct LinkToken(Zeroizing<String>);

impl LinkToken {
    /// The text to hand out.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LinkToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LinkToken(redacted)")
    }
}

/// Appends the unsigned fields (everything but the MAC) of `claims` into `out`.
fn append_signed_text(out: &mut String, claims: &TokenClaims) {
    let _ = write!(out, "{TOKEN_VERSION}.{}.", claims.role.key());
    push_hex(out, claims.session.as_bytes());
    let _ = write!(
        out,
        ".{}.{}.{}.",
        claims.link_generation, claims.epoch, claims.expires_s
    );
    push_hex(out, claims.nonce.as_bytes());
    out.push('.');
    match claims.member {
        Some(member) => push_hex(out, member.as_bytes()),
        None => out.push_str("00000000000000000000000000000000"),
    }
}

fn mac_of(key: &LinkKey, signed: &str) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key.expose())
        .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
    mac.update(signed.as_bytes());
    mac
}

impl LinkKey {
    /// Signs `claims`. Refuses claims the grammar cannot carry: an epoch on a non-join role, a
    /// seat grant without a member, a member on any other role.
    pub fn mint(&self, claims: &TokenClaims) -> Result<LinkToken, TokenIssueError> {
        let cause = match (claims.role, claims.member) {
            (role, _) if role != LinkRole::Join && claims.epoch != 0 => {
                Some(IssueCause::EpochOnNonJoin)
            }
            (LinkRole::Seat, None) => Some(IssueCause::MemberMissing),
            (role, Some(_)) if role != LinkRole::Seat => Some(IssueCause::MemberNotAllowed),
            _ => None,
        };
        if let Some(cause) = cause {
            return Err(TokenIssueError { cause });
        }
        let mut text = String::with_capacity(240);
        append_signed_text(&mut text, claims);
        let mac: [u8; 32] = mac_of(self, &text).finalize().into_bytes().into();
        text.push('.');
        push_hex(&mut text, &mac);
        Ok(LinkToken(Zeroizing::new(text)))
    }

    /// Verifies `text` for one route and returns its claims. The MAC is checked first, in
    /// constant time; the first failing later check names the refusal.
    pub fn verify(
        &self,
        text: &str,
        expectation: &TokenExpectation,
        clock: &dyn Clock,
        spent: &dyn SpentNonces,
    ) -> Result<TokenClaims, TokenError> {
        let refuse = |cause| Err(TokenError { cause });
        let (claims, mac) = match parse(text) {
            Ok(parsed) => parsed,
            Err(cause) => return refuse(cause),
        };
        let signed = &text[..text.rfind('.').unwrap_or(0)];
        if mac_of(self, signed).verify_slice(&mac).is_err() {
            return refuse(TokenCause::BadMac);
        }
        if claims.session != expectation.session {
            return refuse(TokenCause::WrongSession);
        }
        if claims.link_generation != expectation.link_generation {
            return refuse(TokenCause::WrongGeneration);
        }
        if claims.role != expectation.role {
            return refuse(TokenCause::WrongRole);
        }
        if claims.role == LinkRole::Join && claims.epoch != expectation.join_epoch {
            return refuse(TokenCause::StaleJoinEpoch);
        }
        if clock.now_ms() / 1_000 >= claims.expires_s {
            return refuse(TokenCause::Expired);
        }
        if spent.is_spent(&claims.nonce) {
            return refuse(TokenCause::Spent);
        }
        Ok(claims)
    }
}

/// A decimal number in its canonical spelling: digits only, no sign, no leading zero.
fn canonical_u64(text: &str) -> Option<u64> {
    if text.is_empty()
        || !text.bytes().all(|byte| byte.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return None;
    }
    text.parse().ok()
}

fn fixed_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    parse_hex::<N>(text)
}

/// Reads the nine fields; nothing is trusted until the MAC verifies.
fn parse(text: &str) -> Result<(TokenClaims, [u8; 32]), TokenCause> {
    let mut fields = text.split('.');
    let version = fields.next();
    if version != Some(TOKEN_VERSION) {
        return Err(
            if version.is_some_and(|v| v.starts_with('v')) && fields.next().is_some() {
                TokenCause::UnknownVersion
            } else {
                TokenCause::Malformed
            },
        );
    }
    let (
        Some(role),
        Some(session),
        Some(generation),
        Some(epoch),
        Some(expires),
        Some(nonce),
        Some(member),
        Some(mac),
        None,
    ) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    )
    else {
        return Err(TokenCause::Malformed);
    };
    let malformed = || TokenCause::Malformed;
    let role = LinkRole::from_key(role).ok_or_else(malformed)?;
    let session = fixed_hex::<16>(session)
        .and_then(|bytes| SessionId::from_bytes(&bytes).ok())
        .ok_or_else(malformed)?;
    let epoch = canonical_u64(epoch).ok_or_else(malformed)?;
    let member_bytes = fixed_hex::<16>(member).ok_or_else(malformed)?;
    let member = if member_bytes == [0; 16] {
        None
    } else {
        Some(MemberId::from_bytes(&member_bytes).map_err(|_| malformed())?)
    };
    if (role != LinkRole::Join && epoch != 0) || (role == LinkRole::Seat) != member.is_some() {
        return Err(TokenCause::Malformed);
    }
    let claims = TokenClaims {
        role,
        session,
        link_generation: canonical_u64(generation).ok_or_else(malformed)?,
        epoch,
        expires_s: canonical_u64(expires).ok_or_else(malformed)?,
        nonce: TokenNonce(fixed_hex::<16>(nonce).ok_or_else(malformed)?),
        member,
    };
    Ok((claims, fixed_hex::<32>(mac).ok_or_else(malformed)?))
}
