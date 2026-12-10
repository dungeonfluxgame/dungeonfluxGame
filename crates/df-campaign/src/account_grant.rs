//! HMAC-SHA256 signed account grant tokens (`DFACCT1:<base64url>.<hex-mac>`) shared between
//! `df-portal` (minting for authenticated hosts and players) and `df-table-host` (verifying on
//! `JoinRequest::Account`).

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// Environment variable holding the shared secret between `df-hosted` and `df-table-host`.
pub const TABLE_ACCOUNT_SECRET_ENV: &str = "DF_TABLE_ACCOUNT_SECRET";
/// Environment variable naming this table host's audience identifier for host-scoped grants.
pub const TABLE_ID_ENV: &str = "DF_TABLE_ID";
/// Token prefix for version-1 signed account grants.
pub const GRANT_PREFIX: &str = "DFACCT1:";
/// Default grant lifetime (15 minutes).
pub const DEFAULT_GRANT_TTL_MS: u64 = 15 * 60 * 1_000;
/// Maximum accepted token length (4 KiB).
const MAX_TOKEN_BYTES: usize = 4 * 1024;
/// Minimum secret length (16 bytes) to reject weak/empty secrets.
const MIN_SECRET_BYTES: usize = 16;

type HmacSha256 = Hmac<Sha256>;

/// Table role carried by a signed account grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountRole {
    Host,
    Player,
}

/// Verified claims of a signed account grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountGrantClaims {
    pub account_id: String,
    pub display_name: String,
    pub role: AccountRole,
    /// Optional audience binding to a single table/session identifier (required for host grants).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_id: Option<String>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Why minting or verifying an account grant failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountGrantError {
    WeakSecret,
    Malformed,
    InvalidSignature,
    Expired,
}

impl fmt::Display for AccountGrantError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WeakSecret => formatter.write_str("account grant secret is missing or too short"),
            Self::Malformed => formatter.write_str("account grant token is malformed"),
            Self::InvalidSignature => formatter.write_str("account grant signature is invalid"),
            Self::Expired => formatter.write_str("account grant token has expired"),
        }
    }
}

impl std::error::Error for AccountGrantError {}

/// Reads `DF_TABLE_ACCOUNT_SECRET` from the environment if set and at least 16 bytes long.
pub fn secret_from_env() -> Option<Vec<u8>> {
    let raw = std::env::var(TABLE_ACCOUNT_SECRET_ENV).ok()?;
    let trimmed = raw.trim();
    (trimmed.len() >= MIN_SECRET_BYTES).then(|| trimmed.as_bytes().to_vec())
}

/// Mints a signed `DFACCT1:<base64url>.<hex-mac>` token.
pub fn mint(secret: &[u8], claims: &AccountGrantClaims) -> Result<String, AccountGrantError> {
    if secret.len() < MIN_SECRET_BYTES {
        return Err(AccountGrantError::WeakSecret);
    }
    if claims.account_id.trim().is_empty()
        || claims.display_name.trim().is_empty()
        || claims
            .table_id
            .as_deref()
            .is_some_and(|id| id.trim().is_empty())
        || claims.expires_at_ms <= claims.issued_at_ms
    {
        return Err(AccountGrantError::Malformed);
    }
    let json = serde_json::to_vec(claims).map_err(|_| AccountGrantError::Malformed)?;
    let mut payload = String::with_capacity((json.len() * 4).div_ceil(3));
    encode_base64url(&json, &mut payload);
    let mac_hex = compute_mac_hex(secret, payload.as_bytes())?;
    let token = format!("{GRANT_PREFIX}{payload}.{mac_hex}");
    if token.len() > MAX_TOKEN_BYTES {
        return Err(AccountGrantError::Malformed);
    }
    Ok(token)
}

/// Verifies a signed `DFACCT1:<base64url>.<hex-mac>` token and checks expiry against `now_ms`.
pub fn verify(
    secret: &[u8],
    token: &str,
    now_ms: u64,
) -> Result<AccountGrantClaims, AccountGrantError> {
    if secret.len() < MIN_SECRET_BYTES {
        return Err(AccountGrantError::WeakSecret);
    }
    let trimmed = token.trim();
    if trimmed.len() > MAX_TOKEN_BYTES {
        return Err(AccountGrantError::Malformed);
    }
    let body = trimmed
        .strip_prefix(GRANT_PREFIX)
        .ok_or(AccountGrantError::Malformed)?;
    let (payload, mac_hex) = body.split_once('.').ok_or(AccountGrantError::Malformed)?;
    let expected_mac = decode_hex32(mac_hex).ok_or(AccountGrantError::InvalidSignature)?;
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AccountGrantError::WeakSecret)?;
    mac.update(GRANT_PREFIX.as_bytes());
    mac.update(payload.as_bytes());
    mac.verify_slice(&expected_mac)
        .map_err(|_| AccountGrantError::InvalidSignature)?;

    let json = decode_base64url(payload).ok_or(AccountGrantError::Malformed)?;
    let mut claims: AccountGrantClaims =
        serde_json::from_slice(&json).map_err(|_| AccountGrantError::Malformed)?;
    claims.account_id = claims.account_id.trim().to_owned();
    claims.display_name = claims.display_name.trim().to_owned();
    if let Some(table_id) = claims.table_id.take() {
        let trimmed_id = table_id.trim().to_owned();
        if trimmed_id.is_empty() {
            return Err(AccountGrantError::Malformed);
        }
        claims.table_id = Some(trimmed_id);
    }
    if claims.account_id.is_empty() || claims.display_name.is_empty() {
        return Err(AccountGrantError::Malformed);
    }
    if now_ms >= claims.expires_at_ms {
        return Err(AccountGrantError::Expired);
    }
    Ok(claims)
}

fn compute_mac_hex(secret: &[u8], payload: &[u8]) -> Result<String, AccountGrantError> {
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AccountGrantError::WeakSecret)?;
    mac.update(GRANT_PREFIX.as_bytes());
    mac.update(payload);
    let bytes = mac.finalize().into_bytes();
    let mut out = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

fn decode_hex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (idx, chunk) in hex.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn encode_base64url(input: &[u8], out: &mut String) {
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_URL[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64_URL[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(B64_URL[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 12) & 0x3f) as usize] as char);
            out.push(B64_URL[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
}

fn decode_val(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let bytes = input.trim_end_matches('=').as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = decode_val(chunk[0])?;
        let b = decode_val(chunk[1])?;
        let c = decode_val(chunk[2])?;
        let d = decode_val(chunk[3])?;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match remainder {
        [a, b] => {
            let n = (decode_val(*a)? << 18) | (decode_val(*b)? << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        [a, b, c] => {
            let n = (decode_val(*a)? << 18) | (decode_val(*b)? << 12) | (decode_val(*c)? << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => {}
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"test-table-account-secret-0123456789";

    #[test]
    fn mint_and_verify_round_trips_host_and_player_grants() {
        let claims = AccountGrantClaims {
            account_id: "acct_host_42".to_owned(),
            display_name: "Mara".to_owned(),
            role: AccountRole::Host,
            table_id: Some("table-42".to_owned()),
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        };
        let token = mint(SECRET, &claims).expect("mints token");
        assert!(token.starts_with(GRANT_PREFIX));

        let verified = verify(SECRET, &token, 5_000).expect("verifies");
        assert_eq!(verified, claims);

        assert_eq!(
            verify(SECRET, &token, 10_000),
            Err(AccountGrantError::Expired)
        );
        assert_eq!(
            verify(b"wrong-secret-0123456789", &token, 5_000),
            Err(AccountGrantError::InvalidSignature)
        );
        let tampered = format!("{token}x");
        assert_eq!(
            verify(SECRET, &tampered, 5_000),
            Err(AccountGrantError::InvalidSignature)
        );
    }

    #[test]
    fn optional_table_id_round_trips_and_rejects_blank_audience() {
        let player = AccountGrantClaims {
            account_id: "acct_player_7".to_owned(),
            display_name: "Bram".to_owned(),
            role: AccountRole::Player,
            table_id: None,
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        };
        let token = mint(SECRET, &player).expect("mints unscoped player token");
        let verified = verify(SECRET, &token, 5_000).expect("verifies player token");
        assert_eq!(verified.table_id, None);

        let blank_table = AccountGrantClaims {
            table_id: Some("   ".to_owned()),
            ..player
        };
        assert_eq!(
            mint(SECRET, &blank_table),
            Err(AccountGrantError::Malformed)
        );
    }
}
