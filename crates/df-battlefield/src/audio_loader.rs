//! Bounded concurrency queue and transient-retry state machine for battle audio asset fetches
//! (`ALPHA-160`).
//!
//! Keeps at most [`MAX_CONCURRENT_AUDIO_FETCHES`] audio downloads in flight so manifest preloading
//! never floods reverse-proxy stream limits with 95+ simultaneous requests. Transient HTTP
//! (`408`/`429`/`5xx`) and network errors back off and retry up to [`MAX_TRANSIENT_ATTEMPTS`]
//! times, and remain retryable on later playback requests instead of locking permanently failed;
//! only permanent HTTP (`404`/`403`) or audio-decode failures lock as
//! [`AssetState::PermanentFailed`].

use std::collections::{BTreeMap, VecDeque};

/// Maximum audio asset downloads allowed in flight simultaneously.
pub const MAX_CONCURRENT_AUDIO_FETCHES: usize = 4;
/// Maximum automatic attempts for a transient fetch failure during preload/on-demand loading.
pub const MAX_TRANSIENT_ATTEMPTS: u8 = 3;
/// Backoff delays (in milliseconds) after attempt 1, attempt 2, and attempt 3.
pub const RETRY_BACKOFF_MS: [u64; 3] = [300, 900, 2_000];
/// Minimum cooldown (in milliseconds) before a playback request retries a transiently failed sound.
pub const PLAY_RETRY_COOLDOWN_MS: u64 = 1_500;

/// Classification of an audio fetch or decode failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchFailure {
    /// Rate limit (`429`), timeout (`408`), gateway/server error (`5xx`), or network drop.
    Transient,
    /// Missing asset (`404`), forbidden (`403`), bad request (`4xx`), or corrupt audio decode.
    Permanent,
}

/// Classifies an HTTP status code as transient (retryable) or permanent.
#[must_use]
pub fn classify_http_status(status: u16) -> FetchFailure {
    match status {
        408 | 429 | 500 | 502 | 503 | 504 => FetchFailure::Transient,
        _ => FetchFailure::Permanent,
    }
}

/// Lifecycle state of one audio asset address in [`AudioFetchQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetState {
    Queued { attempts: u8 },
    Loading { attempts: u8 },
    Backoff { attempts: u8, retry_after_ms: u64 },
    TransientFailed { last_failed_ms: u64 },
    Ready,
    PermanentFailed,
}

/// Bounded-concurrency scheduler for preloading and on-demand audio asset fetches.
pub struct AudioFetchQueue {
    max_in_flight: usize,
    in_flight: usize,
    priority_queue: VecDeque<String>,
    preload_queue: VecDeque<String>,
    states: BTreeMap<String, AssetState>,
}

impl Default for AudioFetchQueue {
    fn default() -> Self {
        Self::new(MAX_CONCURRENT_AUDIO_FETCHES)
    }
}

impl AudioFetchQueue {
    /// Creates a fetch queue permitting at most `max_in_flight` concurrent downloads (minimum 1).
    #[must_use]
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            max_in_flight: max_in_flight.max(1),
            in_flight: 0,
            priority_queue: VecDeque::new(),
            preload_queue: VecDeque::new(),
            states: BTreeMap::new(),
        }
    }

    /// Number of downloads currently in flight.
    #[cfg(test)]
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Current state of `address`, if known.
    #[must_use]
    pub fn state(&self, address: &str) -> Option<AssetState> {
        self.states.get(address).copied()
    }

    /// Enqueues `address` for background preloading if not already tracked.
    pub fn enqueue_preload(&mut self, address: &str) {
        if self.states.contains_key(address) {
            return;
        }
        let owned = address.to_owned();
        self.states
            .insert(owned.clone(), AssetState::Queued { attempts: 0 });
        self.preload_queue.push_back(owned);
    }

    /// Requests `address` at high priority for immediate playback.
    ///
    /// Unseen addresses jump ahead of background preloads; previously `TransientFailed` addresses
    /// re-enter the queue once [`PLAY_RETRY_COOLDOWN_MS`] has elapsed; `PermanentFailed` entries
    /// are never re-queued.
    pub fn request_now(&mut self, address: &str, now_ms: u64) {
        match self.states.get(address).copied() {
            None => {
                let owned = address.to_owned();
                self.states
                    .insert(owned.clone(), AssetState::Queued { attempts: 0 });
                self.priority_queue.push_back(owned);
            }
            Some(AssetState::TransientFailed { last_failed_ms })
                if now_ms.saturating_sub(last_failed_ms) >= PLAY_RETRY_COOLDOWN_MS =>
            {
                let owned = address.to_owned();
                self.states
                    .insert(owned.clone(), AssetState::Queued { attempts: 0 });
                self.priority_queue.push_back(owned);
            }
            Some(AssetState::Queued { .. }) => {
                if !self.priority_queue.iter().any(|queued| queued == address) {
                    self.priority_queue.push_back(address.to_owned());
                }
            }
            Some(
                AssetState::Loading { .. }
                | AssetState::Backoff { .. }
                | AssetState::TransientFailed { .. }
                | AssetState::Ready
                | AssetState::PermanentFailed,
            ) => {}
        }
    }

    /// Moves any backoff entries whose timer has expired at `now_ms` back into the queue, then
    /// pops the next address to fetch if a concurrency slot is available.
    pub fn pop_next(&mut self, now_ms: u64) -> Option<String> {
        self.promote_due_retries(now_ms);
        if self.in_flight >= self.max_in_flight {
            return None;
        }
        while let Some(address) = self
            .priority_queue
            .pop_front()
            .or_else(|| self.preload_queue.pop_front())
        {
            if let Some(AssetState::Queued { attempts }) = self.states.get(&address).copied() {
                self.states.insert(
                    address.clone(),
                    AssetState::Loading {
                        attempts: attempts.saturating_add(1),
                    },
                );
                self.in_flight += 1;
                return Some(address);
            }
        }
        None
    }

    /// Marks an in-flight download ready and releases its concurrency slot.
    pub fn finish_ready(&mut self, address: &str) {
        if matches!(self.states.get(address), Some(AssetState::Loading { .. })) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        self.states.insert(address.to_owned(), AssetState::Ready);
    }

    /// Records a failed download, releasing its concurrency slot and transitioning to backoff,
    /// retryable transient failure, or permanent failure.
    pub fn finish_failed(&mut self, address: &str, kind: FetchFailure, now_ms: u64) -> AssetState {
        let attempts = match self.states.get(address).copied() {
            Some(AssetState::Loading { attempts }) => {
                self.in_flight = self.in_flight.saturating_sub(1);
                attempts
            }
            _ => 1,
        };
        let next = match kind {
            FetchFailure::Permanent => AssetState::PermanentFailed,
            FetchFailure::Transient => {
                if attempts < MAX_TRANSIENT_ATTEMPTS {
                    let index = usize::from(attempts.saturating_sub(1))
                        .min(RETRY_BACKOFF_MS.len().saturating_sub(1));
                    let delay_ms = RETRY_BACKOFF_MS[index];
                    AssetState::Backoff {
                        attempts,
                        retry_after_ms: now_ms.saturating_add(delay_ms),
                    }
                } else {
                    AssetState::TransientFailed {
                        last_failed_ms: now_ms,
                    }
                }
            }
        };
        self.states.insert(address.to_owned(), next);
        next
    }

    /// Forgets a non-in-flight address (used after evicting a one-shot narration clip).
    pub fn remove(&mut self, address: &str) {
        if !matches!(self.states.get(address), Some(AssetState::Loading { .. })) {
            self.states.remove(address);
        }
    }

    fn promote_due_retries(&mut self, now_ms: u64) {
        let due: Vec<(String, u8)> = self
            .states
            .iter()
            .filter_map(|(address, state)| match *state {
                AssetState::Backoff {
                    attempts,
                    retry_after_ms,
                } if now_ms >= retry_after_ms => Some((address.clone(), attempts)),
                _ => None,
            })
            .collect();
        for (address, attempts) in due {
            self.states
                .insert(address.clone(), AssetState::Queued { attempts });
            self.preload_queue.push_back(address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_concurrency_queue_caps_in_flight_and_prioritizes_on_demand_requests() {
        let mut queue = AudioFetchQueue::new(4);
        for index in 0..95 {
            queue.enqueue_preload(&format!("/battle/audio/sfx-{index:02}.ogg"));
        }

        let mut started = Vec::new();
        while let Some(address) = queue.pop_next(0) {
            started.push(address);
        }
        assert_eq!(started.len(), 4, "never exceeds max_in_flight=4");
        assert_eq!(queue.in_flight(), 4);

        // Request an urgent music track while full; it must jump ahead of remaining 91 preloads.
        queue.request_now("/battle/music/combat.mp3", 10);
        assert_eq!(queue.pop_next(10), None, "still capped at 4 in flight");

        queue.finish_ready(&started[0]);
        assert_eq!(queue.in_flight(), 3);
        assert_eq!(
            queue.pop_next(10).as_deref(),
            Some("/battle/music/combat.mp3"),
            "on-demand playback request jumps ahead of background preload queue"
        );
        assert_eq!(queue.in_flight(), 4);
    }

    #[test]
    fn transient_429_retries_with_backoff_and_remains_retryable_on_play() {
        assert_eq!(classify_http_status(429), FetchFailure::Transient);
        assert_eq!(classify_http_status(502), FetchFailure::Transient);
        assert_eq!(classify_http_status(503), FetchFailure::Transient);
        assert_eq!(classify_http_status(504), FetchFailure::Transient);
        assert_eq!(classify_http_status(404), FetchFailure::Permanent);
        assert_eq!(classify_http_status(403), FetchFailure::Permanent);

        let mut queue = AudioFetchQueue::new(4);
        let track = "/battle/audio/sword.ogg";
        queue.enqueue_preload(track);

        // Attempt 1 fails with 429 -> enters backoff, not permanent failure.
        assert_eq!(queue.pop_next(1_000).as_deref(), Some(track));
        let state = queue.finish_failed(track, FetchFailure::Transient, 1_000);
        assert_eq!(
            state,
            AssetState::Backoff {
                attempts: 1,
                retry_after_ms: 1_000 + RETRY_BACKOFF_MS[0],
            }
        );
        assert_eq!(queue.in_flight(), 0);
        assert_eq!(queue.pop_next(1_299), None);

        // Attempt 2 runs after backoff and fails transiently again.
        assert_eq!(queue.pop_next(1_300).as_deref(), Some(track));
        let state = queue.finish_failed(track, FetchFailure::Transient, 1_300);
        assert_eq!(
            state,
            AssetState::Backoff {
                attempts: 2,
                retry_after_ms: 1_300 + RETRY_BACKOFF_MS[1],
            }
        );

        // Attempt 3 exhausts automatic retries -> TransientFailed (still NOT permanent).
        assert_eq!(queue.pop_next(2_200).as_deref(), Some(track));
        let state = queue.finish_failed(track, FetchFailure::Transient, 2_200);
        assert_eq!(
            state,
            AssetState::TransientFailed {
                last_failed_ms: 2_200,
            }
        );

        // Immediate play inside cooldown does not spam retries.
        queue.request_now(track, 2_500);
        assert_eq!(queue.pop_next(2_500), None);

        // Play after cooldown re-queues and succeeds.
        let after_cooldown = 2_200 + PLAY_RETRY_COOLDOWN_MS;
        queue.request_now(track, after_cooldown);
        assert_eq!(queue.pop_next(after_cooldown).as_deref(), Some(track));
        queue.finish_ready(track);
        assert_eq!(queue.state(track), Some(AssetState::Ready));
    }

    #[test]
    fn permanent_404_or_decode_error_locks_failed_without_retry() {
        let mut queue = AudioFetchQueue::new(4);
        let missing = "/battle/audio/missing.ogg";
        queue.enqueue_preload(missing);
        assert_eq!(queue.pop_next(0).as_deref(), Some(missing));
        let state = queue.finish_failed(missing, FetchFailure::Permanent, 0);
        assert_eq!(state, AssetState::PermanentFailed);
        assert_eq!(queue.in_flight(), 0);

        queue.request_now(missing, 60_000);
        assert_eq!(queue.pop_next(60_000), None);
        assert_eq!(queue.state(missing), Some(AssetState::PermanentFailed));

        // Removing a non-in-flight entry clears its state cleanly (used for narration clips).
        queue.remove(missing);
        assert_eq!(queue.state(missing), None);
    }
}
