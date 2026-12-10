//! Bounded token, account and unauthenticated-client windows. In-flight permits live through the
//! response projection.
use std::{collections::BTreeMap, net::IpAddr, sync::Arc};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAXIMUM_WINDOWS: usize = 4096;
const GLOBAL_PER_MINUTE: u32 = 1_200;

#[derive(Clone, Copy)]
pub struct RatePolicy {
    token_per_minute: u32,
    account_per_minute: u32,
    concurrency: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidRatePolicy;
impl RatePolicy {
    pub fn new(
        token_per_minute: u32,
        account_per_minute: u32,
        concurrency: usize,
    ) -> Result<Self, InvalidRatePolicy> {
        if token_per_minute == 0
            || account_per_minute < token_per_minute
            || account_per_minute > 60_000
            || !(1..=100).contains(&concurrency)
        {
            return Err(InvalidRatePolicy);
        }
        Ok(Self {
            token_per_minute,
            account_per_minute,
            concurrency,
        })
    }
}
impl Default for RatePolicy {
    fn default() -> Self {
        Self {
            token_per_minute: 120,
            account_per_minute: 600,
            concurrency: 10,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ClientPrefix {
    Unknown,
    V4([u8; 3]),
    V6([u8; 6]),
}
fn client_prefix(ip: Option<IpAddr>) -> ClientPrefix {
    match ip {
        None => ClientPrefix::Unknown,
        Some(IpAddr::V4(ip)) => {
            let b = ip.octets();
            ClientPrefix::V4([b[0], b[1], b[2]])
        }
        Some(IpAddr::V6(ip)) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return client_prefix(Some(IpAddr::V4(ip)));
            }
            let b = ip.octets();
            ClientPrefix::V6([b[0], b[1], b[2], b[3], b[4], b[5]])
        }
    }
}
struct TokenWindow {
    window: (u64, u32),
    semaphore: Arc<Semaphore>,
}
pub(super) struct Limits {
    policy: RatePolicy,
    global: (u64, u32),
    unauth_ips: BTreeMap<ClientPrefix, (u64, u32)>,
    accounts: BTreeMap<[u8; 16], (u64, u32)>,
    tokens: BTreeMap<[u8; 16], TokenWindow>,
}
impl Default for Limits {
    fn default() -> Self {
        Self::new(RatePolicy::default())
    }
}
fn has_capacity(window: &(u64, u32), now: u64, maximum: u32) -> bool {
    if now.saturating_sub(window.0) >= 60_000 {
        maximum > 0
    } else {
        window.1 < maximum
    }
}
fn count(window: &mut (u64, u32), now: u64, maximum: u32) -> bool {
    if now.saturating_sub(window.0) >= 60_000 {
        *window = (now, 0);
    }
    if window.1 >= maximum {
        return false;
    }
    window.1 += 1;
    true
}
impl Limits {
    pub(super) fn new(policy: RatePolicy) -> Self {
        Self {
            policy,
            global: (0, 0),
            unauth_ips: BTreeMap::new(),
            accounts: BTreeMap::new(),
            tokens: BTreeMap::new(),
        }
    }

    /// Whether `ip` (or the shared `Unknown` bucket when absent) is still under the
    /// unauthenticated per-prefix limit. Never charges the global PAT budget.
    pub(super) fn unauth_allowed(&mut self, ip: Option<IpAddr>, now: u64) -> bool {
        self.unauth_ips
            .retain(|_, w| now.saturating_sub(w.0) < 60_000);
        let key = client_prefix(ip);
        if self.unauth_ips.len() >= MAXIMUM_WINDOWS && !self.unauth_ips.contains_key(&key) {
            return false;
        }
        self.unauth_ips
            .get(&key)
            .is_none_or(|w| has_capacity(w, now, self.policy.token_per_minute))
    }

    /// Counts one unauthenticated / failed-auth request against `ip`'s prefix bucket (or the
    /// shared `Unknown` bucket when absent). Never charges the global PAT budget.
    pub(super) fn count_unauth(&mut self, ip: Option<IpAddr>, now: u64) -> bool {
        self.unauth_ips
            .retain(|_, w| now.saturating_sub(w.0) < 60_000);
        let key = client_prefix(ip);
        if self.unauth_ips.len() >= MAXIMUM_WINDOWS && !self.unauth_ips.contains_key(&key) {
            return false;
        }
        count(
            self.unauth_ips.entry(key).or_insert((now, 0)),
            now,
            self.policy.token_per_minute,
        )
    }

    /// Admits one authenticated PAT request after checking per-token, per-account, concurrency
    /// and global budgets atomically. Rejected callers never consume the global budget.
    pub(super) fn token(
        &mut self,
        token: [u8; 16],
        account: [u8; 16],
        now: u64,
    ) -> Option<OwnedSemaphorePermit> {
        self.accounts
            .retain(|_, w| now.saturating_sub(w.0) < 60_000);
        self.tokens.retain(|_, w| {
            now.saturating_sub(w.window.0) < 60_000 || Arc::strong_count(&w.semaphore) > 1
        });
        if (self.accounts.len() >= MAXIMUM_WINDOWS && !self.accounts.contains_key(&account))
            || (self.tokens.len() >= MAXIMUM_WINDOWS && !self.tokens.contains_key(&token))
        {
            return None;
        }
        if let Some(existing) = self.tokens.get(&token)
            && !has_capacity(&existing.window, now, self.policy.token_per_minute)
        {
            return None;
        }
        if let Some(existing) = self.accounts.get(&account)
            && !has_capacity(existing, now, self.policy.account_per_minute)
        {
            return None;
        }
        if !has_capacity(&self.global, now, GLOBAL_PER_MINUTE) {
            return None;
        }
        let bucket = self.tokens.entry(token).or_insert_with(|| TokenWindow {
            window: (now, 0),
            semaphore: Arc::new(Semaphore::new(self.policy.concurrency)),
        });
        let permit = Arc::clone(&bucket.semaphore).try_acquire_owned().ok()?;
        if !count(&mut bucket.window, now, self.policy.token_per_minute) {
            return None;
        }
        let _ = count(
            self.accounts.entry(account).or_insert((now, 0)),
            now,
            self.policy.account_per_minute,
        );
        let _ = count(&mut self.global, now, GLOBAL_PER_MINUTE);
        Some(permit)
    }
}
