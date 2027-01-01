//! What every route shares: the canvas under its lock, the event sink and log, the terminal echo
//! and the places the host reads files from.
//!
//! It owns the lock discipline in one place. A route takes the canvas lock briefly and never across
//! an `.await`, and queues new audit lines for the terminal only after the lock is released (the
//! echo never waits for the terminal). It also owns what is shared between readers: the frame,
//! built once for each change (the canvas half, off the runtime threads) and handed to every page
//! as the same bytes, and the signal that wakes the host's clock when something starts to move. It
//! decides nothing about requests: `server` and `playground` own their routes.

mod app;
mod auth;
mod frame;
mod narration;
mod runtime;
#[cfg(test)]
mod tests;

pub use self::app::AppState;
pub(crate) use self::app::SharedEngine;
pub use self::auth::{
    DISPLAY_TOKEN_COOKIE, DISPLAY_TOKEN_ENV, DISPLAY_TOKEN_HEADER, SEAT_KEY_ALT_HEADER,
    SEAT_KEY_COOKIE,
};
pub(crate) use self::auth::{
    PrincipalTunnelGuard, PrincipalTunnelLimiter, constant_time_eq, cookie_value,
    display_token_from_headers, seat_key_candidates, seat_key_from_headers,
};
#[cfg(all(test, feature = "dev-surfaces"))]
pub(crate) use self::frame::BuiltFrame;
pub(crate) use self::frame::{FrameAudience, FrameError};

/// A name for this run of the host: the time it started and the process, so two runs never share
/// one and a page can tell a restarted host from the same one and an older run from a newer. A
/// clock before 1970 reads as zero,
/// and the process number still tells the runs apart.
pub(crate) fn new_boot_id() -> String {
    let nanoseconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    static STARTED_IN_THIS_PROCESS: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let ordinal = STARTED_IN_THIS_PROCESS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Fixed width, so ids sort in the order the runs started and a page can tell an older run.
    format!(
        "{nanoseconds:032x}-{:08x}-{ordinal:08x}",
        std::process::id()
    )
}
