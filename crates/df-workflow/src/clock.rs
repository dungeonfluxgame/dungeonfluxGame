//! Injected clock abstraction and UTC RFC 3339 formatting/parsing for SQLite timestamps.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SECONDS_PER_DAY: u64 = 86_400;
const SECONDS_PER_HOUR: u64 = 3_600;
const SECONDS_PER_MINUTE: u64 = 60;

/// Wall-clock source injected into `WorkflowStore` so tests run deterministically without sleeps.
pub trait WorkflowClock: Send + Sync {
    /// Current UTC timestamp as whole seconds since the Unix epoch.
    fn now_epoch_s(&self) -> u64;
}

/// Production clock backed by `SystemTime::now()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemWorkflowClock;

impl WorkflowClock for SystemWorkflowClock {
    fn now_epoch_s(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs())
    }
}

/// Deterministic clock for tests and replay.
#[derive(Debug)]
pub struct FixedWorkflowClock {
    epoch_s: AtomicU64,
}

impl FixedWorkflowClock {
    pub fn new(epoch_s: u64) -> Self {
        Self {
            epoch_s: AtomicU64::new(epoch_s),
        }
    }

    pub fn advance_s(&self, delta_s: u64) {
        self.epoch_s.fetch_add(delta_s, Ordering::SeqCst);
    }

    pub fn set_epoch_s(&self, epoch_s: u64) {
        self.epoch_s.store(epoch_s, Ordering::SeqCst);
    }
}

impl WorkflowClock for FixedWorkflowClock {
    fn now_epoch_s(&self) -> u64 {
        self.epoch_s.load(Ordering::SeqCst)
    }
}

/// Format Unix epoch seconds as `YYYY-MM-DDTHH:MM:SSZ`, accepted by SQLite `julianday()`.
pub fn format_utc_rfc3339(epoch_s: u64) -> String {
    let days = (epoch_s / SECONDS_PER_DAY) as i64;
    let seconds_in_day = epoch_s % SECONDS_PER_DAY;
    let hour = seconds_in_day / SECONDS_PER_HOUR;
    let minute = (seconds_in_day % SECONDS_PER_HOUR) / SECONDS_PER_MINUTE;
    let second = seconds_in_day % SECONDS_PER_MINUTE;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Parse `YYYY-MM-DDTHH:MM:SSZ` or `YYYY-MM-DDTHH:MM:SS+00:00` into Unix epoch seconds.
pub fn parse_utc_rfc3339(text: &str) -> Option<u64> {
    let core = text
        .strip_suffix('Z')
        .or_else(|| text.strip_suffix("+00:00"))?;
    let (date_part, time_part) = core.split_once('T')?;
    let mut date_iter = date_part.split('-');
    let year: i64 = date_iter.next()?.parse().ok()?;
    let month: u32 = date_iter.next()?.parse().ok()?;
    let day: u32 = date_iter.next()?.parse().ok()?;
    if date_iter.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let mut time_iter = time_part.split(':');
    let hour: u64 = time_iter.next()?.parse().ok()?;
    let minute: u64 = time_iter.next()?.parse().ok()?;
    let second_text = time_iter.next()?;
    if time_iter.next().is_some() {
        return None;
    }
    let second_whole = second_text.split('.').next()?;
    let second: u64 = second_whole.parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    let day_seconds = u64::try_from(days).ok()?.checked_mul(SECONDS_PER_DAY)?;
    day_seconds.checked_add(hour * SECONDS_PER_HOUR + minute * SECONDS_PER_MINUTE + second)
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    // Howard Hinnant's civil-from-days algorithm (Gregorian calendar, epoch 1970-01-01).
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(month <= 2);
    (year, month, day)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    // Howard Hinnant's days-from-civil algorithm (inverse of civil_from_days).
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let month_u64 = u64::from(month);
    let day_u64 = u64::from(day);
    let doy =
        (153 * (if month_u64 > 2 {
            month_u64 - 3
        } else {
            month_u64 + 9
        }) + 2)
            / 5
            + day_u64
            - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}
