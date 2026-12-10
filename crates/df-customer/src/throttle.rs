//! The bounded per-key attempt counters behind `df_auth::throttle`.
//!
//! Keys are keyed hashes (HMAC-SHA256 under a random per-process key) of a normalized email
//! address, an account id or a client IP, so an unknown address throttles exactly like a known one
//! and no address or IP is held in memory in the clear.

use std::{
    collections::HashMap,
    io::{Cursor, Write as _},
    net::IpAddr,
    sync::Mutex,
};

use df_auth::throttle::{ThrottleDecision, ThrottlePolicy, Window, counted, decide};
use df_types::{AccountId, saturating_millis};

use crate::tokens::{RandomUnavailable, keyed_digest, keyed_digest_parts, random_bytes};

/// Keys tracked per scope at once; at the bound, only expired windows are pruned and a full live
/// table fails closed.
pub const MAXIMUM_TRACKED_KEYS: usize = 65_536;

/// What a counter limits. Each has its own policy in the tunables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThrottleScope {
    LoginFailuresPerEmail,
    LoginPerIp,
    SignupPerIp,
    SignupPerEmail,
    ResetPerEmail,
    ResetPerIp,
    VerificationResendPerAccount,
    TokenPagePerIp,
    PasswordChangePerAccount,
    EmailChangePerAccount,
    ProfilePerAccount,
    DataPerAccount,
    /// Checkout creations one account may start in a window, before any processor is called.
    CheckoutPerAccount,
}

impl ThrottleScope {
    const COUNT: usize = 13;

    const fn index(self) -> usize {
        match self {
            Self::LoginFailuresPerEmail => 0,
            Self::LoginPerIp => 1,
            Self::SignupPerIp => 2,
            Self::SignupPerEmail => 3,
            Self::ResetPerEmail => 4,
            Self::ResetPerIp => 5,
            Self::VerificationResendPerAccount => 6,
            Self::TokenPagePerIp => 7,
            Self::PasswordChangePerAccount => 8,
            Self::EmailChangePerAccount => 9,
            Self::ProfilePerAccount => 10,
            Self::DataPerAccount => 11,
            Self::CheckoutPerAccount => 12,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LoginFailuresPerEmail => "login_failures_per_email",
            Self::LoginPerIp => "login_per_ip",
            Self::SignupPerIp => "signup_per_ip",
            Self::SignupPerEmail => "signup_per_email",
            Self::ResetPerEmail => "reset_per_email",
            Self::ResetPerIp => "reset_per_ip",
            Self::VerificationResendPerAccount => "verification_resend_per_account",
            Self::TokenPagePerIp => "token_page_per_ip",
            Self::PasswordChangePerAccount => "password_change_per_account",
            Self::EmailChangePerAccount => "email_change_per_account",
            Self::ProfilePerAccount => "profile_per_account",
            Self::DataPerAccount => "data_per_account",
            Self::CheckoutPerAccount => "checkout_per_account",
        }
    }
}

/// The value a counter is keyed on.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    Email(&'a str),
    Ip(Option<IpAddr>),
    Account(AccountId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    scope: ThrottleScope,
    digest: [u8; 16],
}

/// One attempt counted by `Throttles::reserve`, tied to the exact window it was counted in. Not
/// `Copy`: a refund consumes it, so an attempt is given back at most once.
#[derive(Debug)]
pub struct AttemptToken {
    key: Key,
    window_started_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrackedWindow {
    window: Window,
    expires_at_ms: u64,
}

pub struct Throttles {
    key: [u8; 32],
    capacity: usize,
    windows: Mutex<[HashMap<[u8; 16], TrackedWindow>; ThrottleScope::COUNT]>,
    in_flight: Mutex<HashMap<[u8; 16], u32>>,
}

/// One of at most `MAXIMUM_IN_FLIGHT_PER_EMAIL` sign-ins running for an address at once. A
/// failed sign-in is only counted when it ends, so without this a burst of parallel guesses would
/// all run before the first failure was counted.
pub struct InFlight<'a> {
    throttles: &'a Throttles,
    digest: [u8; 16],
}

/// Sign-in checks that may run at once for one address.
pub const MAXIMUM_IN_FLIGHT_PER_EMAIL: u32 = 2;

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut in_flight = self.throttles.in_flight();
        if let Some(count) = in_flight.get_mut(&self.digest) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                in_flight.remove(&self.digest);
            }
        }
    }
}

impl Throttles {
    pub fn new() -> Result<Self, RandomUnavailable> {
        Self::with_capacity(MAXIMUM_TRACKED_KEYS)
    }

    fn with_capacity(capacity: usize) -> Result<Self, RandomUnavailable> {
        Ok(Self {
            key: random_bytes::<32>()?,
            capacity,
            windows: Mutex::new(std::array::from_fn(|_| HashMap::new())),
            in_flight: Mutex::new(HashMap::new()),
        })
    }

    fn in_flight(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 16], u32>> {
        self.in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Takes one in-flight slot for `email`, or `None` when the address already has the maximum
    /// running. The map holds only entries that are running now.
    pub fn enter_sign_in(&self, email: &str) -> Option<InFlight<'_>> {
        let key = self.key(ThrottleScope::LoginFailuresPerEmail, Subject::Email(email));
        let mut in_flight = self.in_flight();
        let count = in_flight.entry(key.digest).or_insert(0);
        if *count >= MAXIMUM_IN_FLIGHT_PER_EMAIL {
            return None;
        }
        *count += 1;
        Some(InFlight {
            throttles: self,
            digest: key.digest,
        })
    }

    fn key(&self, scope: ThrottleScope, subject: Subject<'_>) -> Key {
        let digest = match subject {
            Subject::Email(email) => keyed_digest_parts(&self.key, &[b"email:", email.as_bytes()]),
            // A request without a peer address shares one counter: the deployment must pass
            // connection info for per-IP limits to be per IP.
            Subject::Ip(None) => keyed_digest(&self.key, b"ip:none"),
            Subject::Ip(Some(ip)) => {
                // `ip:` + longest IPv6 text (45 bytes) fits in 64 bytes.
                let mut buf = [0_u8; 64];
                let mut cursor = Cursor::new(&mut buf[..]);
                let _ = write!(cursor, "ip:{ip}");
                let len = usize::try_from(cursor.position()).unwrap_or(buf.len());
                keyed_digest(&self.key, &buf[..len])
            }
            Subject::Account(account) => {
                keyed_digest_parts(&self.key, &[b"account:", account.as_bytes()])
            }
        };
        let mut short = [0_u8; 16];
        short.copy_from_slice(&digest[..16]);
        Key {
            scope,
            digest: short,
        }
    }

    fn windows(
        &self,
    ) -> std::sync::MutexGuard<'_, [HashMap<[u8; 16], TrackedWindow>; ThrottleScope::COUNT]> {
        // A poisoned map still holds valid windows; counting continues.
        self.windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    /// Whether an attempt may proceed now, without counting it.
    pub fn check(
        &self,
        scope: ThrottleScope,
        subject: Subject<'_>,
        policy: ThrottlePolicy,
        now_ms: u64,
    ) -> ThrottleDecision {
        let key = self.key(scope, subject);
        let current = self.windows()[key.scope.index()]
            .get(&key.digest)
            .map(|entry| entry.window);
        decide(policy, current, now_ms)
    }

    #[cfg(test)]
    /// Counts one attempt.
    pub fn count(
        &self,
        scope: ThrottleScope,
        subject: Subject<'_>,
        policy: ThrottlePolicy,
        now_ms: u64,
    ) {
        let key = self.key(scope, subject);
        let mut all_windows = self.windows();
        let scope_windows = &mut all_windows[key.scope.index()];
        let current = scope_windows.get(&key.digest).map(|entry| entry.window);
        let next = counted(policy, current, now_ms);
        let expires_at_ms = next
            .started_at_ms
            .saturating_add(saturating_millis(policy.window));
        if current.is_none() && scope_windows.len() >= self.capacity {
            prune_expired(scope_windows, now_ms);
            if scope_windows.len() >= self.capacity {
                return;
            }
        }
        scope_windows.insert(
            key.digest,
            TrackedWindow {
                window: next,
                expires_at_ms,
            },
        );
    }

    /// Checks and, when allowed, counts in one step (for limits on every attempt). The check and
    /// the count happen under one lock: of two callers racing for the last place exactly one gets
    /// it.
    pub fn admit(
        &self,
        scope: ThrottleScope,
        subject: Subject<'_>,
        policy: ThrottlePolicy,
        now_ms: u64,
    ) -> ThrottleDecision {
        match self.reserve(scope, subject, policy, now_ms) {
            Ok(_) => ThrottleDecision::Allowed,
            Err(decision) => decision,
        }
    }

    /// Like `admit`, and the counted attempt comes back as an `AttemptToken` that can give it back
    /// later. The error is always `Throttled`.
    pub fn reserve(
        &self,
        scope: ThrottleScope,
        subject: Subject<'_>,
        policy: ThrottlePolicy,
        now_ms: u64,
    ) -> Result<AttemptToken, ThrottleDecision> {
        let key = self.key(scope, subject);
        let mut all_windows = self.windows();
        let scope_windows = &mut all_windows[key.scope.index()];
        let current = scope_windows.get(&key.digest).map(|entry| entry.window);
        let decision = decide(policy, current, now_ms);
        if decision != ThrottleDecision::Allowed {
            return Err(decision);
        }
        let next = counted(policy, current, now_ms);
        let expires_at_ms = next
            .started_at_ms
            .saturating_add(saturating_millis(policy.window));
        if current.is_none() && scope_windows.len() >= self.capacity {
            prune_expired(scope_windows, now_ms);
            if scope_windows.len() >= self.capacity {
                let retry_after_ms = scope_windows
                    .values()
                    .map(|entry| entry.expires_at_ms.saturating_sub(now_ms))
                    .min()
                    .unwrap_or_else(|| saturating_millis(policy.window))
                    .max(1);
                return Err(ThrottleDecision::Throttled { retry_after_ms });
            }
        }
        scope_windows.insert(
            key.digest,
            TrackedWindow {
                window: next,
                expires_at_ms,
            },
        );
        Ok(AttemptToken {
            key,
            window_started_at_ms: next.started_at_ms,
        })
    }

    /// Gives back the attempt `token` reserved (a password that turned out right). It touches only
    /// the window the attempt was counted in: when that window has ended and a newer one has begun
    /// (or the key was evicted), nothing is subtracted from the newer window.
    pub fn refund(&self, token: AttemptToken) {
        if let Some(entry) = self.windows()[token.key.scope.index()].get_mut(&token.key.digest)
            && entry.window.started_at_ms == token.window_started_at_ms
        {
            entry.window.count = entry.window.count.saturating_sub(1);
        }
    }

    #[cfg(test)]
    fn tracked(&self) -> usize {
        self.windows().iter().map(HashMap::len).sum()
    }
}

fn prune_expired(windows: &mut HashMap<[u8; 16], TrackedWindow>, now_ms: u64) {
    windows.retain(|_, entry| now_ms < entry.expires_at_ms);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const POLICY: ThrottlePolicy = ThrottlePolicy {
        limit: 2,
        window: Duration::from_secs(60),
    };

    #[test]
    fn an_unknown_address_is_throttled_exactly_like_a_known_one() {
        let throttles = Throttles::new().unwrap();
        for email in ["known@example.test", "nobody@example.test"] {
            for _ in 0..2 {
                throttles.count(
                    ThrottleScope::ResetPerEmail,
                    Subject::Email(email),
                    POLICY,
                    0,
                );
            }
            assert!(matches!(
                throttles.check(
                    ThrottleScope::ResetPerEmail,
                    Subject::Email(email),
                    POLICY,
                    1
                ),
                ThrottleDecision::Throttled { .. }
            ));
        }
    }

    #[test]
    fn scopes_and_subjects_count_separately() {
        let throttles = Throttles::new().unwrap();
        let email = Subject::Email("robin@example.test");
        for _ in 0..2 {
            throttles.count(ThrottleScope::LoginFailuresPerEmail, email, POLICY, 0);
        }
        assert_eq!(
            throttles.check(ThrottleScope::ResetPerEmail, email, POLICY, 0),
            ThrottleDecision::Allowed
        );
        assert_eq!(
            throttles.check(
                ThrottleScope::LoginFailuresPerEmail,
                Subject::Email("marian@example.test"),
                POLICY,
                0
            ),
            ThrottleDecision::Allowed
        );
    }

    #[test]
    fn last_place_before_ceiling_goes_to_one_caller_and_refund_returns_it() {
        let throttles = Throttles::new().unwrap();
        let subject = Subject::Email("a@example.test");
        let scope = ThrottleScope::LoginFailuresPerEmail;
        assert_eq!(
            throttles.admit(scope, subject, POLICY, 0),
            ThrottleDecision::Allowed
        );
        assert_eq!(
            throttles.admit(scope, subject, POLICY, 0),
            ThrottleDecision::Allowed
        );
        assert!(matches!(
            throttles.admit(scope, subject, POLICY, 0),
            ThrottleDecision::Throttled { .. }
        ));
        let other = Subject::Email("b@example.test");
        let held = throttles.reserve(scope, other, POLICY, 0).unwrap();
        throttles.reserve(scope, other, POLICY, 0).unwrap();
        assert!(throttles.reserve(scope, other, POLICY, 0).is_err());
        throttles.refund(held);
        assert_eq!(
            throttles.check(scope, other, POLICY, 0),
            ThrottleDecision::Allowed
        );
    }

    #[test]
    fn a_refund_gives_back_the_attempt_in_its_own_window_and_never_touches_a_newer_one() {
        let throttles = Throttles::new().unwrap();
        let subject = Subject::Email("a@example.test");
        let scope = ThrottleScope::LoginFailuresPerEmail;
        let old = throttles.reserve(scope, subject, POLICY, 0).unwrap();
        // The window (60 s) ends; a newer one starts and takes both of its places.
        let later = 61_000;
        let first = throttles.reserve(scope, subject, POLICY, later).unwrap();
        let _second = throttles.reserve(scope, subject, POLICY, later).unwrap();
        throttles.refund(old);
        assert!(
            matches!(
                throttles.check(scope, subject, POLICY, later),
                ThrottleDecision::Throttled { .. }
            ),
            "the old window's refund must not free a place in the new one"
        );
        throttles.refund(first);
        assert_eq!(
            throttles.check(scope, subject, POLICY, later),
            ThrottleDecision::Allowed
        );
    }

    #[test]
    fn an_address_has_a_bounded_number_of_sign_ins_in_flight_and_frees_them_on_drop() {
        let throttles = Throttles::new().unwrap();
        let first = throttles.enter_sign_in("robin@example.test").unwrap();
        let second = throttles.enter_sign_in("robin@example.test").unwrap();
        assert!(throttles.enter_sign_in("robin@example.test").is_none());
        assert!(throttles.enter_sign_in("marian@example.test").is_some());
        drop(first);
        let third = throttles.enter_sign_in("robin@example.test");
        assert!(third.is_some());
        drop((second, third));
        assert!(throttles.in_flight().is_empty());
    }

    #[test]
    fn the_map_never_grows_past_its_bound() {
        let throttles = Throttles::new().unwrap();
        for index in 0..(MAXIMUM_TRACKED_KEYS + 10) {
            let ip = IpAddr::from([10, (index >> 16) as u8, (index >> 8) as u8, index as u8]);
            throttles.count(ThrottleScope::LoginPerIp, Subject::Ip(Some(ip)), POLICY, 0);
        }
        assert_eq!(throttles.tracked(), MAXIMUM_TRACKED_KEYS);
    }

    #[test]
    fn short_window_eviction_never_wipes_active_long_window_lockouts() {
        let throttles = Throttles::with_capacity(16).unwrap();
        let login_email_policy =
            crate::tunables::default_policy(ThrottleScope::LoginFailuresPerEmail);
        let login_ip_policy = crate::tunables::default_policy(ThrottleScope::LoginPerIp);
        let token_page_policy = crate::tunables::default_policy(ThrottleScope::TokenPagePerIp);
        let reset_ip_policy = crate::tunables::default_policy(ThrottleScope::ResetPerIp);

        let victim_email = Subject::Email("victim@example.test");
        let attacker_ip = Subject::Ip(Some(IpAddr::from([192, 0, 2, 10])));
        for _ in 0..login_email_policy.limit {
            assert_eq!(
                throttles.admit(
                    ThrottleScope::LoginFailuresPerEmail,
                    victim_email,
                    login_email_policy,
                    0,
                ),
                ThrottleDecision::Allowed
            );
        }
        for _ in 0..login_ip_policy.limit {
            assert_eq!(
                throttles.admit(ThrottleScope::LoginPerIp, attacker_ip, login_ip_policy, 0),
                ThrottleDecision::Allowed
            );
        }

        // Past the 1-minute window of TokenPagePerIp / ResetPerIp, still well inside 15 minutes.
        let later_ms = 61_000;
        for index in 0..32_u8 {
            let ip = Subject::Ip(Some(IpAddr::from([198, 51, 100, index])));
            let _ = throttles.admit(
                ThrottleScope::TokenPagePerIp,
                ip,
                token_page_policy,
                later_ms,
            );
            let _ = throttles.admit(ThrottleScope::ResetPerIp, ip, reset_ip_policy, later_ms);
        }

        assert!(matches!(
            throttles.check(
                ThrottleScope::LoginFailuresPerEmail,
                victim_email,
                login_email_policy,
                later_ms,
            ),
            ThrottleDecision::Throttled { .. }
        ));
        assert!(matches!(
            throttles.check(
                ThrottleScope::LoginPerIp,
                attacker_ip,
                login_ip_policy,
                later_ms,
            ),
            ThrottleDecision::Throttled { .. }
        ));

        // Even within a single scope, pruning uses each entry's own expiry, never the caller's.
        let same_scope = Throttles::with_capacity(4).unwrap();
        let long_policy = ThrottlePolicy {
            limit: 1,
            window: Duration::from_secs(900),
        };
        let short_policy = ThrottlePolicy {
            limit: 1,
            window: Duration::from_secs(60),
        };
        assert_eq!(
            same_scope.admit(ThrottleScope::LoginPerIp, attacker_ip, long_policy, 0),
            ThrottleDecision::Allowed
        );
        for index in 1..4_u8 {
            let ip = Subject::Ip(Some(IpAddr::from([203, 0, 113, index])));
            assert_eq!(
                same_scope.admit(ThrottleScope::LoginPerIp, ip, short_policy, 0),
                ThrottleDecision::Allowed
            );
        }
        // Trigger pruning at 61s with the short policy: expired short entries clear, long survives.
        let newcomer = Subject::Ip(Some(IpAddr::from([203, 0, 113, 99])));
        assert_eq!(
            same_scope.admit(ThrottleScope::LoginPerIp, newcomer, short_policy, later_ms),
            ThrottleDecision::Allowed
        );
        assert!(matches!(
            same_scope.check(
                ThrottleScope::LoginPerIp,
                attacker_ip,
                long_policy,
                later_ms
            ),
            ThrottleDecision::Throttled { .. }
        ));
    }

    #[test]
    fn saturated_live_table_fails_closed_without_evicting_active_lockouts() {
        let capacity = 8;
        let throttles = Throttles::with_capacity(capacity).unwrap();
        let locked_ip = Subject::Ip(Some(IpAddr::from([192, 0, 2, 1])));
        for _ in 0..POLICY.limit {
            assert_eq!(
                throttles.admit(ThrottleScope::LoginPerIp, locked_ip, POLICY, 0),
                ThrottleDecision::Allowed
            );
        }
        assert!(matches!(
            throttles.check(ThrottleScope::LoginPerIp, locked_ip, POLICY, 1_000),
            ThrottleDecision::Throttled { .. }
        ));
        for index in 1..capacity {
            let ip = Subject::Ip(Some(IpAddr::from([192, 0, 2, (index + 1) as u8])));
            assert_eq!(
                throttles.admit(ThrottleScope::LoginPerIp, ip, POLICY, 1_000),
                ThrottleDecision::Allowed
            );
        }
        assert_eq!(throttles.tracked(), capacity);

        // Table is full of live entries: a new key must fail closed rather than evict locked_ip.
        let newcomer = Subject::Ip(Some(IpAddr::from([198, 51, 100, 1])));
        assert!(matches!(
            throttles.admit(ThrottleScope::LoginPerIp, newcomer, POLICY, 2_000),
            ThrottleDecision::Throttled { retry_after_ms } if retry_after_ms > 0
        ));
        assert!(matches!(
            throttles.reserve(ThrottleScope::LoginPerIp, newcomer, POLICY, 2_000),
            Err(ThrottleDecision::Throttled { retry_after_ms }) if retry_after_ms > 0
        ));
        assert!(matches!(
            throttles.check(ThrottleScope::LoginPerIp, locked_ip, POLICY, 2_000),
            ThrottleDecision::Throttled { .. }
        ));
        assert_eq!(throttles.tracked(), capacity);

        // Once the window expires, expired entries are pruned and new keys are admitted again.
        assert_eq!(
            throttles.admit(ThrottleScope::LoginPerIp, newcomer, POLICY, 62_000),
            ThrottleDecision::Allowed
        );
    }
}
