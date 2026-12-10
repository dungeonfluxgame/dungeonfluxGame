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
/// Role marker in the `<hero>` slot authorizing host-only battle routes (such as advancing
/// gauntlet waves) and telemetry routes, never hero hand control.
pub const BATTLE_ROLE_HOST: &str = "*host";
/// Role marker in the `<hero>` slot authorizing TV display and telemetry log routes (including
/// TV opening-hold reports), never host routes or hero hand control.
pub const BATTLE_ROLE_DISPLAY: &str = "*display";
/// Role marker in the `<hero>` slot authorizing battle telemetry/read routes only for a seated
/// phone without an active hero mapping; never display, host, or hero hand control.
pub const BATTLE_ROLE_SEAT: &str = "*seat";
/// Wildcard level marker permitted only for role grants (`*host`, `*display`, `*seat`, `*`) when
/// no concrete battle level is active.
pub const BATTLE_LEVEL_WILDCARD: &str = "*";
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

    /// Decides whether the request carries host-level authorization (e.g. advancing gauntlet
    /// waves). Fails closed by default.
    fn check_host<'a>(&'a self, _headers: &'a HeaderMap) -> SeatCheck<'a> {
        Box::pin(ready(Err(HandError::NotYourHero)))
    }

    /// Decides whether the request carries host-level authorization for `level`.
    fn check_host_for_level<'a>(
        &'a self,
        headers: &'a HeaderMap,
        _level: &'a str,
    ) -> SeatCheck<'a> {
        self.check_host(headers)
    }

    /// Decides whether the request carries TV display or host authorization (e.g. reporting TV
    /// opening-sequence completion or skip). Fails closed by default.
    fn check_display_or_host<'a>(&'a self, _headers: &'a HeaderMap) -> SeatCheck<'a> {
        Box::pin(ready(Err(HandError::NotYourHero)))
    }

    /// Decides whether the request carries TV display or host authorization for `level`.
    fn check_display_or_host_for_level<'a>(
        &'a self,
        headers: &'a HeaderMap,
        _level: &'a str,
    ) -> SeatCheck<'a> {
        self.check_display_or_host(headers)
    }

    /// Decides whether the request carries seated-player or display authorization for battle
    /// telemetry log and read routes. Fails closed by default.
    fn check_telemetry<'a>(&'a self, _headers: &'a HeaderMap) -> SeatCheck<'a> {
        Box::pin(ready(Err(HandError::NotYourHero)))
    }

    /// Decides whether the request carries seated-player or display authorization for `level`.
    fn check_telemetry_for_level<'a>(
        &'a self,
        headers: &'a HeaderMap,
        _level: &'a str,
    ) -> SeatCheck<'a> {
        self.check_telemetry(headers)
    }
}

/// Development seats: any phone plays any hero.
pub struct OpenSeats;

impl HeroSeats for OpenSeats {
    fn check<'a>(&'a self, _: &'a HeaderMap, _: &'a str, _: &'a str) -> SeatCheck<'a> {
        Box::pin(ready(Ok(())))
    }

    fn check_host<'a>(&'a self, _: &'a HeaderMap) -> SeatCheck<'a> {
        Box::pin(ready(Ok(())))
    }

    fn check_display_or_host<'a>(&'a self, _: &'a HeaderMap) -> SeatCheck<'a> {
        Box::pin(ready(Ok(())))
    }

    fn check_telemetry<'a>(&'a self, _: &'a HeaderMap) -> SeatCheck<'a> {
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

    fn verify_grant_token_at<'a>(
        &self,
        grant: &'a str,
        now_ms: u64,
    ) -> Result<(&'a str, &'a str), HandError> {
        let Some(secret) = self.secret.as_deref() else {
            return Err(HandError::NotYourHero);
        };
        let mut parts = grant.trim().split('.');
        let (
            Some(version),
            Some(seat_str),
            Some(hero_str),
            Some(level_str),
            Some(exp_str),
            Some(mac_hex),
            None,
        ) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        )
        else {
            return Err(HandError::NotYourHero);
        };
        if version != "v2" || !is_valid_grant_hero(hero_str) || !is_valid_grant_level(level_str) {
            return Err(HandError::NotYourHero);
        }
        let Some(seat) = parse_canonical_u64(seat_str) else {
            return Err(HandError::NotYourHero);
        };
        if seat == 0 && hero_str != BATTLE_ROLE_DISPLAY {
            return Err(HandError::NotYourHero);
        }
        let Some(exp_ms) = parse_canonical_u64(exp_str) else {
            return Err(HandError::NotYourHero);
        };
        if exp_ms < now_ms {
            return Err(HandError::NotYourHero);
        }
        let Some(provided_mac) = decode_lower_hex_32(mac_hex) else {
            return Err(HandError::NotYourHero);
        };
        let payload = format!("DFBATTLEG2\0{seat}\0{hero_str}\0{level_str}\0{exp_ms}");
        let expected_mac = hmac_sha256(secret, payload.as_bytes());
        if !ct_eq_32(&expected_mac, &provided_mac) {
            return Err(HandError::NotYourHero);
        }
        Ok((hero_str, level_str))
    }

    /// Verifies `grant` for hero hand control of `requested_hero` on `requested_level` at
    /// `now_ms` (Unix epoch milliseconds). Role markers (`*host`, `*display`, or any `*`-prefixed
    /// token other than exact `"*"`) never authorize hero hand control. A level-scoped grant must
    /// match `requested_level` exactly.
    pub fn verify_grant_for_level_at(
        &self,
        grant: &str,
        requested_level: &str,
        requested_hero: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        if requested_level.is_empty() {
            return Err(HandError::NotYourHero);
        }
        let (hero_str, level_str) = self.verify_grant_token_at(grant, now_ms)?;
        if !level_matches(level_str, requested_level) {
            return Err(HandError::NotYourHero);
        }
        if hero_str == "*" {
            return Ok(());
        }
        if hero_str.starts_with('*') || requested_hero.is_empty() || requested_hero.starts_with('*')
        {
            return Err(HandError::NotYourHero);
        }
        if hero_str == requested_hero {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for hero hand control of `requested_hero` at `now_ms` without constraining
    /// level (prefer [`Self::verify_grant_for_level_at`] whenever a level is known).
    pub fn verify_grant_at(
        &self,
        grant: &str,
        requested_hero: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let (hero_str, _) = self.verify_grant_token_at(grant, now_ms)?;
        if hero_str == "*" {
            return Ok(());
        }
        if hero_str.starts_with('*') || requested_hero.is_empty() || requested_hero.starts_with('*')
        {
            return Err(HandError::NotYourHero);
        }
        if hero_str == requested_hero {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for host-only routes (such as advancing gauntlet waves) at `now_ms`.
    pub fn verify_host_grant_at(&self, grant: &str, now_ms: u64) -> Result<(), HandError> {
        let (hero_str, _) = self.verify_grant_token_at(grant, now_ms)?;
        if hero_str == BATTLE_ROLE_HOST || hero_str == "*" {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for host-only routes on `requested_level` at `now_ms`.
    pub fn verify_host_grant_for_level_at(
        &self,
        grant: &str,
        requested_level: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let (hero_str, level_str) = self.verify_grant_token_at(grant, now_ms)?;
        if !level_matches(level_str, requested_level) {
            return Err(HandError::NotYourHero);
        }
        if hero_str == BATTLE_ROLE_HOST || hero_str == "*" {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for TV display or host actions (such as reporting TV opening completion or
    /// skip) at `now_ms`. Rejects normal seated heroes and `*seat` grants.
    pub fn verify_display_or_host_grant_at(
        &self,
        grant: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let (hero_str, _) = self.verify_grant_token_at(grant, now_ms)?;
        if hero_str == BATTLE_ROLE_DISPLAY || hero_str == BATTLE_ROLE_HOST || hero_str == "*" {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for TV display or host actions on `requested_level` at `now_ms`.
    pub fn verify_display_or_host_grant_for_level_at(
        &self,
        grant: &str,
        requested_level: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let (hero_str, level_str) = self.verify_grant_token_at(grant, now_ms)?;
        if !level_matches(level_str, requested_level) {
            return Err(HandError::NotYourHero);
        }
        if hero_str == BATTLE_ROLE_DISPLAY || hero_str == BATTLE_ROLE_HOST || hero_str == "*" {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for battle telemetry/read routes at `now_ms`. Accepts display, host,
    /// seated-without-hero (`*seat`), wildcard, or any seated hero grant.
    pub fn verify_telemetry_grant_at(&self, grant: &str, now_ms: u64) -> Result<(), HandError> {
        let (hero_str, _) = self.verify_grant_token_at(grant, now_ms)?;
        if hero_str == BATTLE_ROLE_DISPLAY
            || hero_str == BATTLE_ROLE_HOST
            || hero_str == BATTLE_ROLE_SEAT
            || hero_str == "*"
            || (!hero_str.is_empty() && !hero_str.starts_with('*'))
        {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }

    /// Verifies `grant` for battle telemetry/read routes on `requested_level` at `now_ms`.
    pub fn verify_telemetry_grant_for_level_at(
        &self,
        grant: &str,
        requested_level: &str,
        now_ms: u64,
    ) -> Result<(), HandError> {
        let (hero_str, level_str) = self.verify_grant_token_at(grant, now_ms)?;
        if !level_matches(level_str, requested_level) {
            return Err(HandError::NotYourHero);
        }
        if hero_str == BATTLE_ROLE_DISPLAY
            || hero_str == BATTLE_ROLE_HOST
            || hero_str == BATTLE_ROLE_SEAT
            || hero_str == "*"
            || (!hero_str.is_empty() && !hero_str.starts_with('*'))
        {
            Ok(())
        } else {
            Err(HandError::NotYourHero)
        }
    }
}

fn level_matches(grant_level: &str, requested_level: &str) -> bool {
    !requested_level.is_empty()
        && (grant_level == BATTLE_LEVEL_WILDCARD || grant_level == requested_level)
}

fn grant_header(headers: &HeaderMap) -> Result<&str, HandError> {
    let mut values = headers.get_all(BATTLE_SEAT_GRANT_HEADER).iter();
    let Some(first) = values.next() else {
        return Err(HandError::NotYourHero);
    };
    if values.next().is_some() {
        return Err(HandError::NotYourHero);
    }
    first.to_str().map_err(|_| HandError::NotYourHero)
}

impl HeroSeats for SignedBattleSeats {
    fn check<'a>(&'a self, headers: &'a HeaderMap, level: &'a str, hero: &'a str) -> SeatCheck<'a> {
        let outcome = grant_header(headers)
            .and_then(|grant| self.verify_grant_for_level_at(grant, level, hero, now_unix_ms()));
        Box::pin(ready(outcome))
    }

    fn check_host<'a>(&'a self, headers: &'a HeaderMap) -> SeatCheck<'a> {
        let outcome =
            grant_header(headers).and_then(|grant| self.verify_host_grant_at(grant, now_unix_ms()));
        Box::pin(ready(outcome))
    }

    fn check_host_for_level<'a>(&'a self, headers: &'a HeaderMap, level: &'a str) -> SeatCheck<'a> {
        let outcome = grant_header(headers)
            .and_then(|grant| self.verify_host_grant_for_level_at(grant, level, now_unix_ms()));
        Box::pin(ready(outcome))
    }

    fn check_display_or_host<'a>(&'a self, headers: &'a HeaderMap) -> SeatCheck<'a> {
        let outcome = grant_header(headers)
            .and_then(|grant| self.verify_display_or_host_grant_at(grant, now_unix_ms()));
        Box::pin(ready(outcome))
    }

    fn check_display_or_host_for_level<'a>(
        &'a self,
        headers: &'a HeaderMap,
        level: &'a str,
    ) -> SeatCheck<'a> {
        let outcome = grant_header(headers).and_then(|grant| {
            self.verify_display_or_host_grant_for_level_at(grant, level, now_unix_ms())
        });
        Box::pin(ready(outcome))
    }

    fn check_telemetry<'a>(&'a self, headers: &'a HeaderMap) -> SeatCheck<'a> {
        let outcome = grant_header(headers)
            .and_then(|grant| self.verify_telemetry_grant_at(grant, now_unix_ms()));
        Box::pin(ready(outcome))
    }

    fn check_telemetry_for_level<'a>(
        &'a self,
        headers: &'a HeaderMap,
        level: &'a str,
    ) -> SeatCheck<'a> {
        let outcome = grant_header(headers).and_then(|grant| {
            self.verify_telemetry_grant_for_level_at(grant, level, now_unix_ms())
        });
        Box::pin(ready(outcome))
    }
}

fn sign_battle_seat_grant_raw(
    secret: &str,
    seat: u64,
    hero: &str,
    level: &str,
    exp_ms: u64,
) -> Option<String> {
    let key = secret.trim();
    if key.len() < MIN_BATTLE_SEAT_SECRET_BYTES
        || (seat == 0 && hero != BATTLE_ROLE_DISPLAY)
        || !is_valid_grant_hero(hero)
        || !is_valid_grant_level(level)
    {
        return None;
    }
    let payload = format!("DFBATTLEG2\0{seat}\0{hero}\0{level}\0{exp_ms}");
    let mac = encode_lower_hex_32(&hmac_sha256(key.as_bytes(), payload.as_bytes()));
    Some(format!("v2.{seat}.{hero}.{level}.{exp_ms}.{mac}"))
}

/// Signs a level-scoped `v2.<seat>.<hero>.<level>.<exp_ms>.<hex_hmac_sha256>` battle seat grant
/// token using `secret`. Returns `None` if `secret` is shorter than
/// [`MIN_BATTLE_SEAT_SECRET_BYTES`] bytes after trimming, if `seat == 0` for any role other than
/// [`BATTLE_ROLE_DISPLAY`], if `level == "*"` for a player hero (wildcard levels are allowed only
/// for role grants `*host`, `*display`, `*seat`, `*`), or if `hero`/`level` contain disallowed
/// characters.
pub fn sign_battle_seat_grant_for_level(
    secret: &str,
    seat: u64,
    hero: &str,
    level: &str,
    exp_ms: u64,
) -> Option<String> {
    if level == BATTLE_LEVEL_WILDCARD && !hero.starts_with('*') {
        return None;
    }
    sign_battle_seat_grant_raw(secret, seat, hero, level, exp_ms)
}

/// Signs a `v2` battle seat grant token with wildcard level (`*`) for legacy/role callers; prefer
/// [`sign_battle_seat_grant_for_level`] to bind grants to a concrete battle level.
pub fn sign_battle_seat_grant(secret: &str, seat: u64, hero: &str, exp_ms: u64) -> Option<String> {
    sign_battle_seat_grant_raw(secret, seat, hero, BATTLE_LEVEL_WILDCARD, exp_ms)
}

fn is_valid_grant_hero(hero: &str) -> bool {
    !hero.is_empty()
        && !hero
            .chars()
            .any(|ch| ch == '.' || ch == '\0' || ch == '\r' || ch == '\n' || ch.is_whitespace())
}

fn is_valid_grant_level(level: &str) -> bool {
    !level.is_empty()
        && !level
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
    let (pairs, _) = bytes.as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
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

    fn header_with_grant(grant: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(grant).expect("header"),
        );
        headers
    }

    #[tokio::test]
    async fn role_grants_enforce_least_privilege_for_hero_host_and_telemetry() {
        let open = OpenSeats;
        assert_eq!(open.check_host(&HeaderMap::new()).await, Ok(()));
        assert_eq!(open.check_telemetry(&HeaderMap::new()).await, Ok(()));

        let seats = SignedBattleSeats::new(Some(SECRET));
        let future_ms = now_unix_ms().saturating_add(60_000);

        // Missing header fails closed on host and telemetry checks.
        assert_eq!(
            seats.check_host(&HeaderMap::new()).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check_telemetry(&HeaderMap::new()).await,
            Err(HandError::NotYourHero)
        );

        // `*host` authorizes host and telemetry checks, NEVER hero hand control.
        let host_grant = sign_battle_seat_grant(SECRET, 1, BATTLE_ROLE_HOST, future_ms).unwrap();
        let host_headers = header_with_grant(&host_grant);
        assert_eq!(seats.check_host(&host_headers).await, Ok(()));
        assert_eq!(seats.check_telemetry(&host_headers).await, Ok(()));
        assert_eq!(
            seats.check(&host_headers, "lvl", "hero-1").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&host_headers, "lvl", BATTLE_ROLE_HOST).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&host_headers, "lvl", "").await,
            Err(HandError::NotYourHero)
        );

        // `*display` (unseated seat 0 or seated) authorizes telemetry ONLY, NEVER host or hero.
        for seat in [0_u64, 2] {
            let display_grant =
                sign_battle_seat_grant(SECRET, seat, BATTLE_ROLE_DISPLAY, future_ms).unwrap();
            let display_headers = header_with_grant(&display_grant);
            assert_eq!(seats.check_telemetry(&display_headers).await, Ok(()));
            assert_eq!(
                seats.check_host(&display_headers).await,
                Err(HandError::NotYourHero)
            );
            assert_eq!(
                seats.check(&display_headers, "lvl", "hero-1").await,
                Err(HandError::NotYourHero)
            );
            assert_eq!(
                seats
                    .check(&display_headers, "lvl", BATTLE_ROLE_DISPLAY)
                    .await,
                Err(HandError::NotYourHero)
            );
        }

        // Seated hero grant authorizes its own hero and telemetry, NEVER host or another hero.
        let hero_grant = sign_battle_seat_grant(SECRET, 3, "hero-1", future_ms).unwrap();
        let hero_headers = header_with_grant(&hero_grant);
        assert_eq!(seats.check(&hero_headers, "lvl", "hero-1").await, Ok(()));
        assert_eq!(seats.check_telemetry(&hero_headers).await, Ok(()));
        assert_eq!(
            seats.check_host(&hero_headers).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&hero_headers, "lvl", "hero-2").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&hero_headers, "lvl", "*").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&hero_headers, "lvl", BATTLE_ROLE_HOST).await,
            Err(HandError::NotYourHero)
        );

        // Wildcard `"*"` authorizes hero, host, and telemetry.
        let wildcard_grant = sign_battle_seat_grant(SECRET, 1, "*", future_ms).unwrap();
        let wildcard_headers = header_with_grant(&wildcard_grant);
        assert_eq!(
            seats.check(&wildcard_headers, "lvl", "hero-1").await,
            Ok(())
        );
        assert_eq!(seats.check_host(&wildcard_headers).await, Ok(()));
        assert_eq!(seats.check_telemetry(&wildcard_headers).await, Ok(()));

        // Unknown `*`-prefixed role marker fails closed everywhere.
        let unknown_role = sign_battle_seat_grant(SECRET, 1, "*unknown", future_ms).unwrap();
        let unknown_headers = header_with_grant(&unknown_role);
        assert_eq!(
            seats.check(&unknown_headers, "lvl", "*unknown").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check_host(&unknown_headers).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check_telemetry(&unknown_headers).await,
            Err(HandError::NotYourHero)
        );

        // Expired role grants fail closed.
        let expired_host = sign_battle_seat_grant(SECRET, 1, BATTLE_ROLE_HOST, 1_000).unwrap();
        let expired_display =
            sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, 1_000).unwrap();
        assert_eq!(
            seats.verify_host_grant_at(&expired_host, 1_001),
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.verify_telemetry_grant_at(&expired_display, 1_001),
            Err(HandError::NotYourHero)
        );
    }

    #[tokio::test]
    async fn display_or_host_seat_role_duplicate_headers_and_zero_seat_are_enforced() {
        let open = OpenSeats;
        assert_eq!(open.check_display_or_host(&HeaderMap::new()).await, Ok(()));

        let seats = SignedBattleSeats::new(Some(SECRET));
        let future_ms = now_unix_ms().saturating_add(60_000);

        let host_grant = sign_battle_seat_grant(SECRET, 1, BATTLE_ROLE_HOST, future_ms).unwrap();
        let display_grant =
            sign_battle_seat_grant(SECRET, 0, BATTLE_ROLE_DISPLAY, future_ms).unwrap();
        let seat_grant = sign_battle_seat_grant(SECRET, 2, BATTLE_ROLE_SEAT, future_ms).unwrap();
        let hero_grant = sign_battle_seat_grant(SECRET, 3, "hero-1", future_ms).unwrap();
        let wildcard_grant = sign_battle_seat_grant(SECRET, 1, "*", future_ms).unwrap();

        // check_display_or_host accepts *display, *host, and *; rejects *seat and <hero>.
        assert_eq!(
            seats
                .check_display_or_host(&header_with_grant(&display_grant))
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_display_or_host(&header_with_grant(&host_grant))
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_display_or_host(&header_with_grant(&wildcard_grant))
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_display_or_host(&header_with_grant(&seat_grant))
                .await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats
                .check_display_or_host(&header_with_grant(&hero_grant))
                .await,
            Err(HandError::NotYourHero)
        );

        // `*seat` authorizes check_telemetry ONLY, never display_or_host, host, or hero hand.
        let seat_headers = header_with_grant(&seat_grant);
        assert_eq!(seats.check_telemetry(&seat_headers).await, Ok(()));
        assert_eq!(
            seats.check_host(&seat_headers).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&seat_headers, "lvl", "hero-1").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check(&seat_headers, "lvl", BATTLE_ROLE_SEAT).await,
            Err(HandError::NotYourHero)
        );

        // Duplicate grant headers fail closed across all checks even when both are valid.
        let mut duplicate = header_with_grant(&host_grant);
        duplicate.append(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(&host_grant).expect("header"),
        );
        assert_eq!(
            seats.check_host(&duplicate).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check_display_or_host(&duplicate).await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats.check_telemetry(&duplicate).await,
            Err(HandError::NotYourHero)
        );

        // Seat 0 is rejected for every role except `*display` at both sign and verify time.
        for role in ["*", BATTLE_ROLE_HOST, BATTLE_ROLE_SEAT, "hero-1"] {
            assert_eq!(sign_battle_seat_grant(SECRET, 0, role, future_ms), None);
            let payload = format!("DFBATTLEG2\00\0{role}\0church\0{future_ms}");
            let mac = encode_lower_hex_32(&hmac_sha256(SECRET.as_bytes(), payload.as_bytes()));
            let raw_zero = format!("v2.0.{role}.church.{future_ms}.{mac}");
            assert_eq!(
                seats.verify_telemetry_grant_at(&raw_zero, 1_000),
                Err(HandError::NotYourHero)
            );
            assert_eq!(
                seats.verify_host_grant_at(&raw_zero, 1_000),
                Err(HandError::NotYourHero)
            );
            assert_eq!(
                seats.verify_display_or_host_grant_at(&raw_zero, 1_000),
                Err(HandError::NotYourHero)
            );
            assert_eq!(
                seats.verify_grant_at(&raw_zero, "hero-1", 1_000),
                Err(HandError::NotYourHero)
            );
        }
    }

    #[tokio::test]
    async fn level_scoped_grant_for_level_a_is_rejected_on_level_b() {
        let seats = SignedBattleSeats::new(Some(SECRET));
        let future_ms = now_unix_ms().saturating_add(60_000);

        // Player hero grants MUST bind a concrete level (wildcard `*` rejected at mint time).
        assert_eq!(
            sign_battle_seat_grant_for_level(SECRET, 1, "hero-1", BATTLE_LEVEL_WILDCARD, future_ms),
            None
        );

        let level_a_hero =
            sign_battle_seat_grant_for_level(SECRET, 1, "hero-1", "level_a", future_ms)
                .expect("mints level_a hero grant");
        let level_a_headers = header_with_grant(&level_a_hero);

        assert_eq!(
            seats.check(&level_a_headers, "level_a", "hero-1").await,
            Ok(())
        );
        assert_eq!(
            seats.check(&level_a_headers, "level_b", "hero-1").await,
            Err(HandError::NotYourHero),
            "grant minted for level_a must be rejected on level_b"
        );
        assert_eq!(
            seats
                .check_telemetry_for_level(&level_a_headers, "level_a")
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_telemetry_for_level(&level_a_headers, "level_b")
                .await,
            Err(HandError::NotYourHero),
            "level-scoped grant must not read telemetry on another level"
        );

        let level_a_host =
            sign_battle_seat_grant_for_level(SECRET, 1, BATTLE_ROLE_HOST, "level_a", future_ms)
                .expect("mints level_a host grant");
        let host_headers = header_with_grant(&level_a_host);
        assert_eq!(
            seats.check_host_for_level(&host_headers, "level_a").await,
            Ok(())
        );
        assert_eq!(
            seats.check_host_for_level(&host_headers, "level_b").await,
            Err(HandError::NotYourHero)
        );
        assert_eq!(
            seats
                .check_display_or_host_for_level(&host_headers, "level_a")
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_display_or_host_for_level(&host_headers, "level_b")
                .await,
            Err(HandError::NotYourHero)
        );

        let level_a_display =
            sign_battle_seat_grant_for_level(SECRET, 0, BATTLE_ROLE_DISPLAY, "level_a", future_ms)
                .expect("mints level_a display grant");
        let display_headers = header_with_grant(&level_a_display);
        assert_eq!(
            seats
                .check_display_or_host_for_level(&display_headers, "level_a")
                .await,
            Ok(())
        );
        assert_eq!(
            seats
                .check_display_or_host_for_level(&display_headers, "level_b")
                .await,
            Err(HandError::NotYourHero)
        );

        // Legacy unscoped v1 tokens are rejected outright.
        let v1_payload = format!("DFBATTLEG1\01\0hero-1\0{future_ms}");
        let v1_mac = encode_lower_hex_32(&hmac_sha256(SECRET.as_bytes(), v1_payload.as_bytes()));
        let v1_token = format!("v1.1.hero-1.{future_ms}.{v1_mac}");
        assert_eq!(
            seats
                .check(&header_with_grant(&v1_token), "level_a", "hero-1")
                .await,
            Err(HandError::NotYourHero)
        );
    }
}
