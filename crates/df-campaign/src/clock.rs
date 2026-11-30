//! The service's only source of "now".
//!
//! TODO(S1-01): moves into `df-types` (request B-2); `df-customer::Clock` becomes a re-export.

use std::time::{SystemTime, UNIX_EPOCH};

use df_types::saturating_millis;

pub trait Clock: Send + Sync + 'static {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        // A clock before 1970 reads as the epoch; a clock past u64 milliseconds cannot occur.
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, saturating_millis)
    }
}

/// A source of elapsed time that never goes back, whatever happens to the wall clock. Used where
/// a wall-clock correction must not revive something (replay tracking).
pub trait MonotonicClock: Send + Sync + 'static {
    /// Milliseconds since an arbitrary fixed start of this clock.
    fn elapsed_ms(&self) -> u64;
}

/// The operating system's monotonic clock, from when it was created.
pub struct InstantClock(std::time::Instant);

impl InstantClock {
    /// A clock that reads zero now.
    pub fn new() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Default for InstantClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MonotonicClock for InstantClock {
    fn elapsed_ms(&self) -> u64 {
        saturating_millis(self.0.elapsed())
    }
}

#[cfg(any(test, feature = "test-fakes"))]
pub use fake::{FakeClock, FakeMonotonicClock};

#[cfg(any(test, feature = "test-fakes"))]
mod fake {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    /// A clock tests move by hand. Clones share one time.
    #[derive(Clone)]
    pub struct FakeClock(Arc<AtomicU64>);

    impl FakeClock {
        pub fn at(now_ms: u64) -> Self {
            Self(Arc::new(AtomicU64::new(now_ms)))
        }

        pub fn set_ms(&self, now_ms: u64) {
            self.0.store(now_ms, Ordering::SeqCst);
        }

        pub fn advance_ms(&self, by_ms: u64) {
            self.0.fetch_add(by_ms, Ordering::SeqCst);
        }
    }

    /// A monotonic clock tests move by hand; it only moves forward. Clones share one time.
    #[derive(Clone)]
    pub struct FakeMonotonicClock(Arc<AtomicU64>);

    impl FakeMonotonicClock {
        /// A clock reading zero.
        pub fn new() -> Self {
            Self(Arc::new(AtomicU64::new(0)))
        }

        /// Moves the clock forward.
        pub fn advance_ms(&self, by_ms: u64) {
            // Saturates, like the arithmetic that reads it: the clock never wraps back.
            let _ = self
                .0
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
                    Some(now.saturating_add(by_ms))
                });
        }
    }

    impl Default for FakeMonotonicClock {
        fn default() -> Self {
            Self::new()
        }
    }

    impl super::MonotonicClock for FakeMonotonicClock {
        fn elapsed_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl super::Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
}
