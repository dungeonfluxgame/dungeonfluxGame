//! The per-account checkout creation window (`checkout_per_account` in `content/portal.json`).
//!
//! The window is enforced in the database, inside the transaction that inserts a new receipt
//! (`processor::admit`), so it is atomic with the receipt and shared by every hosted instance. This
//! type only carries the configured policy.

use df_auth::throttle::ThrottlePolicy;
use df_types::saturating_millis;

/// How many new checkouts one account may start per window.
pub(super) struct CreationLimit {
    policy: ThrottlePolicy,
}

impl CreationLimit {
    pub(super) fn new(policy: ThrottlePolicy) -> Self {
        Self { policy }
    }

    /// New checkouts allowed per window.
    pub(super) fn limit(&self) -> u32 {
        self.policy.limit
    }

    /// The window in milliseconds.
    pub(super) fn window_ms(&self) -> u64 {
        saturating_millis(self.policy.window)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_policy_is_carried_in_milliseconds() {
        let limit = CreationLimit::new(ThrottlePolicy {
            limit: 10,
            window: Duration::from_secs(3600),
        });
        assert_eq!((limit.limit(), limit.window_ms()), (10, 3_600_000));
    }
}
