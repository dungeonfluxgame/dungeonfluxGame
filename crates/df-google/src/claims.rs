//! ID-token validation: RS256 signature against Google's published key, then the OIDC claims.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use subtle::ConstantTimeEq;

use df_customer::{EmailAddress, OAuthExchange, OAuthFailure, OAuthIdentity};

use crate::keys::SigningKey;

/// Google token lifetime and clock skew are bounded.
const MAXIMUM_TOKEN_AGE_S: u64 = 3600;
const CLOCK_SKEW_S: u64 = 60;
const FRESH_AUTHENTICATION_S: u64 = 300;

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: String,
    #[serde(default, deserialize_with = "authorized_party")]
    azp: Option<String>,
    exp: u64,
    iat: u64,
    nonce: String,
    email: String,
    email_verified: bool,
    auth_time: Option<u64>,
}

fn authorized_party<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    /// RFC 7515 4.1.11: a token naming critical extensions we do not implement is refused.
    #[serde(default, deserialize_with = "present")]
    crit: Option<serde_json::Value>,
}

/// Distinguishes an absent member from an explicit `null`: any `crit` member is refused.
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

struct Segments<'a> {
    header: &'a str,
    payload: &'a str,
    signature: &'a str,
    signing_input: &'a str,
}

fn split(token: &str) -> Result<Segments<'_>, OAuthFailure> {
    let mut segments = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (
        segments.next().filter(|part| !part.is_empty()),
        segments.next(),
        segments.next().filter(|part| !part.is_empty()),
        segments.next(),
    ) else {
        return Err(OAuthFailure::Malformed);
    };
    Ok(Segments {
        header,
        payload,
        signature,
        signing_input: &token[..header.len() + 1 + payload.len()],
    })
}

/// The `kid` the token claims to be signed with. Only RS256 with no `crit` extension is
/// accepted, so `none`, HMAC and unsupported critical extensions are refused before any key is
/// fetched.
pub(super) fn key_id(token: &str) -> Result<String, OAuthFailure> {
    let header = URL_SAFE_NO_PAD
        .decode(split(token)?.header)
        .map_err(|_| OAuthFailure::Malformed)?;
    let header: Header = serde_json::from_slice(&header).map_err(|_| OAuthFailure::Malformed)?;
    if header.alg != "RS256" || header.crit.is_some() {
        return Err(OAuthFailure::Rejected);
    }
    Ok(header.kid)
}

pub(super) fn validate(
    token: &str,
    client_id: &str,
    request: &OAuthExchange<'_>,
    key: &SigningKey,
) -> Result<OAuthIdentity, OAuthFailure> {
    let segments = split(token)?;
    let signature = URL_SAFE_NO_PAD
        .decode(segments.signature)
        .map_err(|_| OAuthFailure::Malformed)?;
    key.verify(segments.signing_input.as_bytes(), &signature)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(segments.payload)
        .map_err(|_| OAuthFailure::Malformed)?;
    let claims: Claims = serde_json::from_slice(&bytes).map_err(|_| OAuthFailure::Malformed)?;
    if !matches!(
        claims.iss.as_str(),
        "https://accounts.google.com" | "accounts.google.com"
    ) || claims.aud != client_id
        || claims
            .azp
            .as_deref()
            .is_some_and(|party| party != client_id)
        || claims.exp <= request.now_s
        || claims.iat > request.now_s.saturating_add(CLOCK_SKEW_S)
        || claims.iat >= claims.exp
        || request.now_s.saturating_sub(claims.iat) > MAXIMUM_TOKEN_AGE_S
        || claims.sub.is_empty()
        || claims.sub.len() > 256
        || claims.sub.chars().any(char::is_control)
        || !bool::from(
            claims
                .nonce
                .as_bytes()
                .ct_eq(request.nonce.expose().as_bytes()),
        )
    {
        return Err(OAuthFailure::Rejected);
    }
    if !claims.email_verified {
        return Err(OAuthFailure::EmailNotVerified);
    }
    if request.require_fresh
        && !claims.auth_time.is_some_and(|time| {
            time <= request.now_s && request.now_s.saturating_sub(time) <= FRESH_AUTHENTICATION_S
        })
    {
        return Err(OAuthFailure::FreshAuthenticationRequired);
    }
    Ok(OAuthIdentity {
        subject: claims.sub,
        email: EmailAddress::parse(&claims.email).map_err(|_| OAuthFailure::Malformed)?,
        authenticated_at_s: claims.auth_time,
    })
}
