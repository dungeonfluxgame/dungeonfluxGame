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
/// Token prefix for version-1 signed per-session TV display grants.
pub const DISPLAY_GRANT_PREFIX: &str = "DFDISP1:";
/// Default grant lifetime (15 minutes).
pub const DEFAULT_GRANT_TTL_MS: u64 = 15 * 60 * 1_000;
/// Default TV display grant lifetime (12 hours).
pub const DEFAULT_DISPLAY_TTL_MS: u64 = 12 * 60 * 60 * 1_000;
/// Minimum length of a URL-safe session identifier (128-bit hex is 32 chars).
pub const MIN_SESSION_ID_LEN: usize = 16;
/// Maximum length of a URL-safe session identifier.
pub const MAX_SESSION_ID_LEN: usize = 64;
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
    /// Optional verified account credit balance (micro-USD) from the portal so standalone hosts
    /// can seed the player's spendable balance for Shared Session Compute Authorization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_balance_micro_usd: Option<u64>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Verified claims of a signed per-session TV display grant (`DFDISP1:...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayGrantClaims {
    pub session_id: String,
    /// Optional host account identifier so a standalone table host can seed the host's closed-loop
    /// balance and initial Shared Session Compute Authorization as soon as the TV opens, even
    /// before the host opens a player handset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_account_id: Option<String>,
    /// Optional verified host account credit balance (micro-USD, clamped to the FinCEN pilot cap)
    /// from the portal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_account_balance_micro_usd: Option<u64>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Whether `id` is a valid, unguessable-length URL-safe session identifier
/// (`16..=64` ASCII `[A-Za-z0-9_-]`, never sequential integers or path traversal).
pub fn is_valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (MIN_SESSION_ID_LEN..=MAX_SESSION_ID_LEN).contains(&bytes.len())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Generates a fresh cryptographic 128-bit lowercase hex session identifier (32 chars).
pub fn mint_session_id() -> Result<String, AccountGrantError> {
    let bytes = crate::secrets::random_bytes::<16>().map_err(|_| AccountGrantError::Malformed)?;
    Ok(crate::secrets::hex(&bytes))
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
    let mac_hex = compute_mac_hex(secret, GRANT_PREFIX, payload.as_bytes())?;
    let token = format!("{GRANT_PREFIX}{payload}.{mac_hex}");
    if token.len() > MAX_TOKEN_BYTES {
        return Err(AccountGrantError::Malformed);
    }
    Ok(token)
}

/// Mints a signed per-session TV display grant (`DFDISP1:<base64url>.<hex-mac>`).
pub fn mint_display(
    secret: &[u8],
    claims: &DisplayGrantClaims,
) -> Result<String, AccountGrantError> {
    if secret.len() < MIN_SECRET_BYTES {
        return Err(AccountGrantError::WeakSecret);
    }
    if !is_valid_session_id(&claims.session_id)
        || claims
            .host_account_id
            .as_deref()
            .is_some_and(|id| id.trim().is_empty())
        || claims.expires_at_ms <= claims.issued_at_ms
    {
        return Err(AccountGrantError::Malformed);
    }
    let json = serde_json::to_vec(claims).map_err(|_| AccountGrantError::Malformed)?;
    let mut payload = String::with_capacity((json.len() * 4).div_ceil(3));
    encode_base64url(&json, &mut payload);
    let mac_hex = compute_mac_hex(secret, DISPLAY_GRANT_PREFIX, payload.as_bytes())?;
    let token = format!("{DISPLAY_GRANT_PREFIX}{payload}.{mac_hex}");
    if token.len() > MAX_TOKEN_BYTES {
        return Err(AccountGrantError::Malformed);
    }
    Ok(token)
}

/// Verifies a signed `DFDISP1:<base64url>.<hex-mac>` display token against `expected_session_id`
/// and checks expiry against `now_ms`.
pub fn verify_display(
    secret: &[u8],
    token: &str,
    expected_session_id: &str,
    now_ms: u64,
) -> Result<DisplayGrantClaims, AccountGrantError> {
    if secret.len() < MIN_SECRET_BYTES {
        return Err(AccountGrantError::WeakSecret);
    }
    if !is_valid_session_id(expected_session_id) {
        return Err(AccountGrantError::Malformed);
    }
    let trimmed = token.trim();
    if trimmed.len() > MAX_TOKEN_BYTES {
        return Err(AccountGrantError::Malformed);
    }
    let body = trimmed
        .strip_prefix(DISPLAY_GRANT_PREFIX)
        .ok_or(AccountGrantError::Malformed)?;
    let (payload, mac_hex) = body.split_once('.').ok_or(AccountGrantError::Malformed)?;
    let expected_mac = decode_hex32(mac_hex).ok_or(AccountGrantError::InvalidSignature)?;
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AccountGrantError::WeakSecret)?;
    mac.update(DISPLAY_GRANT_PREFIX.as_bytes());
    mac.update(payload.as_bytes());
    mac.verify_slice(&expected_mac)
        .map_err(|_| AccountGrantError::InvalidSignature)?;

    let json = decode_base64url(payload).ok_or(AccountGrantError::Malformed)?;
    let mut claims: DisplayGrantClaims =
        serde_json::from_slice(&json).map_err(|_| AccountGrantError::Malformed)?;
    if let Some(host_account_id) = claims.host_account_id.take() {
        let trimmed_id = host_account_id.trim().to_owned();
        if trimmed_id.is_empty() {
            return Err(AccountGrantError::Malformed);
        }
        claims.host_account_id = Some(trimmed_id);
    }
    if !is_valid_session_id(&claims.session_id) {
        return Err(AccountGrantError::Malformed);
    }
    let matches_session = claims.session_id.len() == expected_session_id.len()
        && claims
            .session_id
            .bytes()
            .zip(expected_session_id.bytes())
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !matches_session {
        return Err(AccountGrantError::InvalidSignature);
    }
    if now_ms >= claims.expires_at_ms {
        return Err(AccountGrantError::Expired);
    }
    Ok(claims)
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

fn compute_mac_hex(
    secret: &[u8],
    prefix: &str,
    payload: &[u8],
) -> Result<String, AccountGrantError> {
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| AccountGrantError::WeakSecret)?;
    mac.update(prefix.as_bytes());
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
            account_balance_micro_usd: Some(10_000_000),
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
            account_balance_micro_usd: None,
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

    #[test]
    fn display_grants_bind_strictly_to_one_session_and_reject_cross_session_or_account_tokens() {
        let session_a = mint_session_id().expect("mints session a");
        let session_b = mint_session_id().expect("mints session b");
        assert_ne!(session_a, session_b);
        assert!(is_valid_session_id(&session_a));
        assert!(!is_valid_session_id("1"));
        assert!(!is_valid_session_id("../etc/passwd"));
        assert!(!is_valid_session_id("short-id"));

        let claims = DisplayGrantClaims {
            session_id: session_a.clone(),
            host_account_id: None,
            host_account_balance_micro_usd: None,
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        };
        let token = mint_display(SECRET, &claims).expect("mints display token");
        assert!(token.starts_with(DISPLAY_GRANT_PREFIX));

        assert_eq!(
            verify_display(SECRET, &token, &session_a, 5_000),
            Ok(claims)
        );
        assert_eq!(
            verify_display(SECRET, &token, &session_b, 5_000),
            Err(AccountGrantError::InvalidSignature)
        );
        assert_eq!(
            verify_display(SECRET, &token, &session_a, 10_000),
            Err(AccountGrantError::Expired)
        );
        assert_eq!(
            verify_display(b"wrong-secret-0123456789", &token, &session_a, 5_000),
            Err(AccountGrantError::InvalidSignature)
        );

        // An account token cannot be accepted as a display token.
        let acct = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_1".to_owned(),
                display_name: "Host".to_owned(),
                role: AccountRole::Host,
                table_id: Some(session_a.clone()),
                account_balance_micro_usd: None,
                issued_at_ms: 1_000,
                expires_at_ms: 10_000,
            },
        )
        .expect("mints account token");
        assert_eq!(
            verify_display(SECRET, &acct, &session_a, 5_000),
            Err(AccountGrantError::Malformed)
        );
    }

    #[test]
    fn display_grants_round_trip_optional_host_funding_and_accept_legacy_tokens() {
        let session_id = mint_session_id().expect("mints session id");

        // 1. Funded display grant round-trips host funding metadata.
        let funded = DisplayGrantClaims {
            session_id: session_id.clone(),
            host_account_id: Some("acct_host_99".to_owned()),
            host_account_balance_micro_usd: Some(10_000_000),
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        };
        let funded_token = mint_display(SECRET, &funded).expect("mints funded display token");
        assert_eq!(
            verify_display(SECRET, &funded_token, &session_id, 5_000),
            Ok(funded)
        );

        // Blank host_account_id is rejected as malformed.
        let blank_host = DisplayGrantClaims {
            session_id: session_id.clone(),
            host_account_id: Some("   ".to_owned()),
            host_account_balance_micro_usd: Some(5_000_000),
            issued_at_ms: 1_000,
            expires_at_ms: 10_000,
        };
        assert_eq!(
            mint_display(SECRET, &blank_host),
            Err(AccountGrantError::Malformed)
        );

        // 2. Legacy DFDISP1 token without host funding fields remains valid (backward compatible).
        let legacy_json =
            format!(r#"{{"session_id":"{session_id}","issued_at_ms":1000,"expires_at_ms":10000}}"#);
        let mut legacy_payload = String::new();
        encode_base64url(legacy_json.as_bytes(), &mut legacy_payload);
        let legacy_mac = compute_mac_hex(SECRET, DISPLAY_GRANT_PREFIX, legacy_payload.as_bytes())
            .expect("computes legacy mac");
        let legacy_token = format!("{DISPLAY_GRANT_PREFIX}{legacy_payload}.{legacy_mac}");
        assert_eq!(
            verify_display(SECRET, &legacy_token, &session_id, 5_000),
            Ok(DisplayGrantClaims {
                session_id,
                host_account_id: None,
                host_account_balance_micro_usd: None,
                issued_at_ms: 1_000,
                expires_at_ms: 10_000,
            })
        );
    }
}
