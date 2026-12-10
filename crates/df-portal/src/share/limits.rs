//! Anonymous lookup limits retain only /24 or /48 prefixes for one minute, never viewer history.
use std::{collections::BTreeMap, net::IpAddr};
const MAXIMUM_PREFIXES: usize = 4096;
#[derive(Clone, Copy)]
pub struct PublicSharePolicy {
    global_per_minute: u32,
    prefix_per_minute: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPublicSharePolicy;
impl PublicSharePolicy {
    pub fn new(
        global_per_minute: u32,
        prefix_per_minute: u32,
    ) -> Result<Self, InvalidPublicSharePolicy> {
        if prefix_per_minute == 0
            || prefix_per_minute > global_per_minute
            || global_per_minute > 60_000
        {
            return Err(InvalidPublicSharePolicy);
        }
        Ok(Self {
            global_per_minute,
            prefix_per_minute,
        })
    }
}
impl Default for PublicSharePolicy {
    fn default() -> Self {
        Self {
            global_per_minute: 600,
            prefix_per_minute: 60,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Prefix {
    Unknown,
    V4([u8; 3]),
    V6([u8; 6]),
}
fn prefix(ip: Option<IpAddr>) -> Prefix {
    match ip {
        None => Prefix::Unknown,
        Some(IpAddr::V4(ip)) => {
            let b = ip.octets();
            Prefix::V4([b[0], b[1], b[2]])
        }
        Some(IpAddr::V6(ip)) => {
            if let Some(ip) = ip.to_ipv4_mapped() {
                return prefix(Some(IpAddr::V4(ip)));
            }
            let b = ip.octets();
            Prefix::V6([b[0], b[1], b[2], b[3], b[4], b[5]])
        }
    }
}
pub(super) struct PublicLimits {
    policy: PublicSharePolicy,
    global: (u64, u32),
    prefixes: BTreeMap<Prefix, (u64, u32)>,
}
fn has_capacity(bucket: &(u64, u32), now: u64, maximum: u32) -> bool {
    if now.saturating_sub(bucket.0) >= 60_000 {
        maximum > 0
    } else {
        bucket.1 < maximum
    }
}
fn count(bucket: &mut (u64, u32), now: u64, maximum: u32) -> bool {
    if now.saturating_sub(bucket.0) >= 60_000 {
        *bucket = (now, 0);
    }
    if bucket.1 >= maximum {
        return false;
    }
    bucket.1 += 1;
    true
}
impl PublicLimits {
    pub(super) fn new(policy: PublicSharePolicy) -> Self {
        Self {
            policy,
            global: (0, 0),
            prefixes: BTreeMap::new(),
        }
    }
    pub(super) fn admit(&mut self, ip: Option<IpAddr>, now: u64) -> bool {
        self.prefixes
            .retain(|_, w| now.saturating_sub(w.0) < 60_000);
        let key = prefix(ip);
        if self.prefixes.len() >= MAXIMUM_PREFIXES && !self.prefixes.contains_key(&key) {
            return false;
        }
        if let Some(bucket) = self.prefixes.get(&key)
            && !has_capacity(bucket, now, self.policy.prefix_per_minute)
        {
            return false;
        }
        if !has_capacity(&self.global, now, self.policy.global_per_minute) {
            return false;
        }
        if !count(
            self.prefixes.entry(key).or_insert((now, 0)),
            now,
            self.policy.prefix_per_minute,
        ) {
            return false;
        }
        count(&mut self.global, now, self.policy.global_per_minute)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn share_lookup_limits_group_ip_prefixes_and_expire_their_buckets() {
        let mut limits = PublicLimits::new(PublicSharePolicy::new(100, 2).unwrap());
        assert!(limits.admit(Some("192.0.2.1".parse().unwrap()), 0));
        assert!(limits.admit(Some("192.0.2.2".parse().unwrap()), 0));
        assert!(!limits.admit(Some("192.0.2.3".parse().unwrap()), 0));
        assert!(limits.admit(Some("192.0.3.1".parse().unwrap()), 0));
        assert!(limits.admit(Some("192.0.2.3".parse().unwrap()), 60_000));
    }

    #[test]
    fn single_ip_flood_cannot_exhaust_global_share_budget() {
        let mut limits = PublicLimits::new(PublicSharePolicy::new(10, 2).unwrap());
        let attacker: IpAddr = "192.0.2.1".parse().unwrap();
        for index in 0..50 {
            assert_eq!(limits.admit(Some(attacker), 0), index < 2);
        }
        for net in ["198.51.100.1", "203.0.113.1", "192.0.3.1", "192.0.4.1"] {
            let ip: IpAddr = net.parse().unwrap();
            assert!(limits.admit(Some(ip), 0));
            assert!(limits.admit(Some(ip), 0));
        }
        assert!(!limits.admit(Some("192.0.5.1".parse().unwrap()), 0));
    }

    #[test]
    fn unknown_ip_is_rate_limited_and_cannot_exhaust_global_budget() {
        let mut limits = PublicLimits::new(PublicSharePolicy::new(10, 2).unwrap());
        for index in 0..20 {
            assert_eq!(limits.admit(None, 0), index < 2);
        }
        assert!(limits.admit(Some("198.51.100.1".parse().unwrap()), 0));
        assert!(limits.admit(None, 60_000));
        assert!(limits.admit(None, 60_000));
        assert!(!limits.admit(None, 60_000));
    }
}
