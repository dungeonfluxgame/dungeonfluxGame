//! How long the page waits before asking the host again after the host could not be reached.
//!
//! Uses full-jitter exponential backoff (`500ms -> 15s` cap) so rolling deploys and carrier drops
//! never trigger lockstep thundering-herd reconnect storms.

/// Base wait after the first reconnect failure, in milliseconds.
pub const RECONNECT_BASE_MS: u64 = 500;
/// Maximum exponential backoff ceiling before full jitter is applied, in milliseconds.
pub const RECONNECT_CAP_MS: u64 = 15_000;

/// Deterministic exponential ceiling after `failures` consecutive failures (`1` is the first).
pub fn retry_ceiling_ms(failures: u32) -> u64 {
    let doublings = failures.saturating_sub(1).min(16);
    RECONNECT_BASE_MS
        .saturating_mul(1_u64 << doublings)
        .min(RECONNECT_CAP_MS)
}

/// Full-jitter backoff delay in `[0, retry_ceiling_ms(failures)]` for an injected unit random draw
/// in `[0.0, 1.0)`. Non-finite draws fall back to the midpoint so callers never panic.
pub fn full_jitter_delay_ms(failures: u32, unit_random: f64) -> u64 {
    let ceiling = retry_ceiling_ms(failures);
    let factor = if unit_random.is_finite() {
        unit_random.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let scaled = ((ceiling as f64) * factor).round();
    (scaled as u64).min(ceiling)
}

/// Reconnect wait after `failures` consecutive failures. Browser builds apply full jitter via
/// `Math.random()`; native builds return the deterministic ceiling for replayable tests.
pub fn retry_delay_ms(failures: u32) -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        full_jitter_delay_ms(failures, js_sys::Math::random())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        retry_ceiling_ms(failures)
    }
}
