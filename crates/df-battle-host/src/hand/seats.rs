//! Which phone may play which hero: the port where a table binds hero control to its seats
//! (planning/battle-integration.md, "Seat binding"). Every phone request that names a hero (its
//! view, claim, release and act) is checked here before the battle is touched. The development
//! host has no seats: [`OpenSeats`] lets any phone play any hero, as the dev claim always has.
//! Production hosts (or any host with [`BATTLE_SEAT_SECRET_ENV`] configured) use
//! [`SignedBattleSeats`], which fails closed without a valid HMAC-SHA256 seat grant.
use std::future::{Future, ready};
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::HeaderMap;
use sha2::{Digest, Sha256};

use df_battle_hand::wire::HandError;

/// Environment variable holding the shared HMAC-SHA256 secret for signed battle seat grants.
pub const BATTLE_SEAT_SECRET_ENV: &str = "DF_BATTLE_SEAT_SECRET";
/// HTTP / gRPC header carrying a signed battle seat grant token.
pub const BATTLE_SEAT_GRANT_HEADER: &str = "x-dungeonflux-battle-seat-grant";
/// Minimum trimmed byte length required for [`BATTLE_SEAT_SECRET_ENV`].
pub const MIN_BATTLE_SEAT_SECRET_BYTES: usize = 16;

/// The answer of a [`HeroSeats`] check, awaited by the route.
pub type SeatCheck<'a> = Pin<Box<dyn Future<Output = Result<(), HandError>> + Send + 'a>>;

/// Decides whether the phone that sent a request may play a hero. A table implements it over its
/// seat book: the request's seat key (in `headers`) names a seat, and the seat's hero must be
/// `hero`; otherwise [`HandError::NotYourHero`] (or [`HandError::UnknownHero`] for a hero no seat
/// plays). It answers only from what the table already holds; it never changes the battle.
pub trait HeroSeats: Send + Sync {
    fn check<'a>(&'a self, headers: &'a HeaderMap, level: &'a str, hero: &'a str) -> SeatCheck<'a>;
}

/// Development seats: any phone plays any hero.
pub struct OpenSeats;

impl HeroSeats for OpenSeats {
    fn check<'a>(&'a self, _: &'a HeaderMap, _: &'a str, _: &'a str) -> SeatCheck<'a> {
        Box::pin(ready(Ok(())))
    }
}

/// Production seats verified via HMAC-SHA256 grants in [`BATTLE_SEAT_GRANT_HEADER`].
///
/// Fails closed (returns [`HandError::NotYourHero`] for every request) when no secret of at least
/// [`MIN_BATTLE_SEAT_SECRET_BYTES`] bytes is configured.
pub struct SignedBattleSeats {
    secret: Option<Vec<u8>>,
}

impl SignedBattleSeats {
    /// Builds [`SignedBattleSeats`] from [`BATTLE_SEAT_SECRET_ENV`], failing closed if the
    /// variable is unset or shorter than [`MIN_BATTLE_SEAT_SECRET_BYTES`] bytes after trimming.
    pub fn from_env_or_closed() -> Self {
        let env_secret = std::env::var(BATTLE_SEAT_SECRET_ENV).ok();
        Self::new(env_secret.as_deref())
    }

    /// Builds [`SignedBattleSeats`] from an explicit optional secret, failing closed if absent or
    /// shorter than [`MIN_BATTLE_SEAT_SECRET_BYTES`] bytes after trimming.
    pub fn new(secret: Option<&str>) -> Self {
        let key = secret
            .map(str::trim)
            .filter(|trimmed| trimmed.len() >= MIN_BATTLE_SEAT_SECRET_BYTES)
            .map(|trimmed| trimmed.as_bytes().to_vec());
        Self { secret: key }
    }

    /// Verifies `grant` for `requested_hero` at `now_ms` (Unix epoch milliseconds).
    pub fn verify_grant_at(
        &self,
        grant: &str,
        requested_hero: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let Some(secret) = self.secret.as_deref() else {
            return Err(HandError::NotYourHero);
        };
        let mut parts = grant.trim().split('.');
        let (Some(version), Some(seat_str), Some(hero_str), Some(exp_str), Some(mac_hex), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(HandError::NotYourHero);
        };
        if version != "v1" || !is_valid_grant_hero(hero_str) {
            return Err(HandError::NotYourHero);
        }
        let Some(seat) = parse_canonical_u64(seat_str) else {
            return Err(HandError::NotYourHero);
        };
        let Some(exp_ms) = parse_canonical_u64(exp_str) else {
            return Err(HandError::NotYourHero);
        };
        if exp_ms < now_ms {
            return Err(HandError::NotYourHero);
        }
        let Some(provided_mac) = decode_lower_hex_32(mac_hex) else {
            return Err(HandError::NotYourHero);
        };
        let payload = format!("DFBATTLEG1\0{seat}\0{hero_str}\0{exp_ms}");
        let expected_mac = hmac_sha256(secret, payload.as_bytes());
        if !ct_eq_32(&expected_mac, &provided_mac) {
            return Err(HandError::NotYourHero);
        }
        if hero_str == "*" || (!requested_hero.is_empty() && hero_str == requested_hero) {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }
}

impl HeroSeats for SignedBattleSeats {
    fn check<'a>(&'a self, headers: &'a HeaderMap, _: &'a str, hero: &'a str) -> SeatCheck<'a> {
        let outcome = headers
            .get(BATTLE_SEAT_GRANT_HEADER)
            .and_then(|value| value.to_str().ok())
            .ok_or(HandError::NotYourHero)
            .and_then(|grant| self.verify_grant_at(grant, hero, now_unix_ms()));
        Box::pin(ready(outcome))
    }
}

/// Signs a `v1.<seat>.<hero>.<exp_ms>.<hex_hmac_sha256>` battle seat grant token using `secret`.
/// Returns `None` if `secret` is shorter than [`MIN_BATTLE_SEAT_SECRET_BYTES`] bytes after
/// trimming or if `hero` contains disallowed characters.
pub fn sign_battle_seat_grant(secret: &str, seat: u64, hero: &str, exp_ms: u64) -> Option<String> {
    let key = secret.trim();
    if key.len() < MIN_BATTLE_SEAT_SECRET_BYTES || !is_valid_grant_hero(hero) {
        return None;
    }
    let payload = format!("DFBATTLEG1\0{seat}\0{hero}\0{exp_ms}");
    let mac = encode_lower_hex_32(&hmac_sha256(key.as_bytes(), payload.as_bytes()));
    Some(format!("v1.{seat}.{hero}.{exp_ms}.{mac}"))
}

fn is_valid_grant_hero(hero: &str) -> bool {
    !hero.is_empty()
        && !hero
            .chars()
            .any(|ch| ch == '.' || ch == '\0' || ch == '\r' || ch == '\n' || ch.is_whitespace())
}

fn parse_canonical_u64(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value = text.parse::<u64>().ok()?;
    (value.to_string() == text).then_some(value)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_LEN: usize = 64;
    let mut key_block = [0u8; BLOCK_LEN];
    if key.len() > BLOCK_LEN {
        let hashed = Sha256::digest(key);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_LEN];
    let mut opad = [0x5cu8; BLOCK_LEN];
    for ((i_byte, o_byte), &k_byte) in ipad.iter_mut().zip(opad.iter_mut()).zip(&key_block) {
        *i_byte ^= k_byte;
        *o_byte ^= k_byte;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

fn ct_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in left.iter().zip(right.iter()) {
        diff |= lhs ^ rhs;
    }
    diff == 0
}

fn decode_lower_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        let hi = nibble(pair[0])?;
        let lo = nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn encode_lower_hex_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const SECRET: &str = "0123456789abcdef-battle-seat-secret";

    #[test]
    fn signed_seats_fail_closed_when_secret_missing_or_short() {
        let missing = SignedBattleSeats::new(None);
        let short = SignedBattleSeats::new(Some("too-short-15chr"));
        let grant = sign_battle_seat_grant(SECRET, 1, "hero_1", 10_000).expect("signed");
        assert_eq!(
            missing.verify_grant_at(&grant, "hero_1", 5_000),
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            short.verify_grant_at(&grant, "hero_1", 5_000),
            Err(HandError::NotYourHero)
        );
    }

    #[test]
    fn signed_seats_accept_matching_and_wildcard_and_reject_tampered_expired_or_cross_hero() {
        let seats = SignedBattleSeats::new(Some(SECRET));
        let grant = sign_battle_seat_grant(SECRET, 7, "hero_fighter", 20_000).expect("signed");
        let wildcard = sign_battle_seat_grant(SECRET, 7, "*", 20_000).expect("wildcard");

        assert_eq!(
            seats.verify_grant_at(&grant, "hero_fighter", 20_000),
            Ok(())
        );
        assert_eq!(
            seats.verify_grant_at(&wildcard, "hero_wizard", 15_000),
            Ok(())
        );
        assert_eq!(seats.verify_grant_at(&wildcard, "", 15_000), Ok(()));

        // Cross-hero and empty hero refused for single-hero grant.
        assert_eq!(
            seats.verify_grant_at(&grant, "hero_wizard", 15_000),
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.verify_grant_at(&grant, "", 15_000),
            Err(HandError::NotYourHero)
        );

        // Expired grant refused.
        assert_eq!(
            seats.verify_grant_at(&grant, "hero_fighter", 20_001),
            Err(HandError::NotYourHero)
        );

        // Tampered MAC refused.
        let mut tampered = grant.clone();
        let last = tampered.pop().expect("hex char");
        tampered.push(if last == '0' { '1' } else { '0' });
        assert_eq!(
            seats.verify_grant_at(&tampered, "hero_fighter", 15_000),
            Err(HandError::NotYourHero)
        );

        // Wrong secret refused.
        let other = SignedBattleSeats::new(Some("different-secret-0123456789abcdef"));
        assert_eq!(
            other.verify_grant_at(&grant, "hero_fighter", 15_000),
            Err(HandError::NotYourHero)
        );
    }

    #[tokio::test]
    async fn signed_seats_check_reads_header_and_open_seats_allows_empty_hero() {
        let open = OpenSeats;
        assert_eq!(open.check(&HeaderMap::new(), "lvl", "").await, Ok(()));

        let seats = SignedBattleSeats::new(Some(SECRET));
        assert_eq!(
            seats.check(&HeaderMap::new(), "lvl", "hero").await,
            Err(HandError::NotYourHero)
        );
        let future_ms = now_unix_ms().saturating_add(60_000);
        let grant = sign_battle_seat_grant(SECRET, 3, "hero", future_ms).expect("grant");
        let mut headers = HeaderMap::new();
        headers.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(&grant).expect("header"),
        );
        assert_eq!(seats.check(&headers, "lvl", "hero").await, Ok(()));
        assert_eq!(
            seats.check(&headers, "lvl", "other").await,
            Err(HandError::NotYourHero)
        );
    }
}
