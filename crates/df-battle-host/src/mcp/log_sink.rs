//! Bounded structured battle log ring buffer ([`LogSink`]) forwarding every event to
//! `df_observe::record_audit_line`.
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Maximum structured log entries retained in [`LogSink`]'s ring buffer.
pub const MAX_LOG_ENTRIES: usize = 500;

/// Default number of log entries returned by `logs_query` when `limit` is omitted.
const DEFAULT_LOGS_LIMIT: usize = 100;

/// One structured battle log entry captured in [`LogSink`] and forwarded to `df_observe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleLogEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub subsystem: String,
    pub level: String,
    pub event: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub fields: Map<String, Value>,
}

struct LogSinkState {
    next_seq: u64,
    entries: VecDeque<BattleLogEntry>,
}

/// Bounded structured log ring buffer that forwards every event to `df_observe::record_audit_line`
/// while retaining the most recent [`MAX_LOG_ENTRIES`] entries for live MCP inspection.
pub struct LogSink {
    state: Mutex<LogSinkState>,
}

impl Default for LogSink {
    fn default() -> Self {
        Self::new()
    }
}

impl LogSink {
    /// Creates an empty log ring buffer with capacity [`MAX_LOG_ENTRIES`].
    pub fn new() -> Self {
        Self {
            state: Mutex::new(LogSinkState {
                next_seq: 1,
                entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
            }),
        }
    }

    /// Records a structured battle event into the ring buffer and forwards it to `df_observe`.
    pub fn record(
        &self,
        subsystem: &str,
        level: &str,
        event: &str,
        message: impl Into<String>,
        fields: Map<String, Value>,
    ) -> BattleLogEntry {
        let message = message.into();
        let timestamp_ms = now_unix_ms();
        let entry = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            let entry = BattleLogEntry {
                seq,
                timestamp_ms,
                subsystem: subsystem.to_owned(),
                level: level.to_owned(),
                event: event.to_owned(),
                message,
                fields,
            };
            if state.entries.len() >= MAX_LOG_ENTRIES {
                state.entries.pop_front();
            }
            state.entries.push_back(entry.clone());
            entry
        };
        df_observe::record_audit_line("BATTLE", format_audit_line(&entry));
        entry
    }

    /// Records a structured battle event without cloning the stored entry for the caller.
    pub(crate) fn record_event(
        &self,
        subsystem: &str,
        level: &str,
        event: &str,
        message: impl Into<String>,
        fields: Map<String, Value>,
    ) {
        let message = message.into();
        let timestamp_ms = now_unix_ms();
        let audit_line = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            let entry = BattleLogEntry {
                seq,
                timestamp_ms,
                subsystem: subsystem.to_owned(),
                level: level.to_owned(),
                event: event.to_owned(),
                message,
                fields,
            };
            let line = format_audit_line(&entry);
            if state.entries.len() >= MAX_LOG_ENTRIES {
                state.entries.pop_front();
            }
            state.entries.push_back(entry);
            line
        };
        df_observe::record_audit_line("BATTLE", audit_line);
    }

    /// Queries retained log entries filtered by optional `subsystem` and `level`, returning up to
    /// `limit` most recent entries in chronological order.
    pub fn query(
        &self,
        subsystem: Option<&str>,
        level: Option<&str>,
        limit: Option<usize>,
    ) -> Vec<BattleLogEntry> {
        let max_items = limit.unwrap_or(DEFAULT_LOGS_LIMIT).min(MAX_LOG_ENTRIES);
        if max_items == 0 {
            return Vec::new();
        }
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut matched: Vec<BattleLogEntry> = state
            .entries
            .iter()
            .rev()
            .filter(|entry| {
                subsystem.is_none_or(|sub| entry.subsystem.eq_ignore_ascii_case(sub))
                    && level.is_none_or(|lvl| entry.level.eq_ignore_ascii_case(lvl))
            })
            .take(max_items)
            .cloned()
            .collect();
        matched.reverse();
        matched
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

fn format_audit_line(entry: &BattleLogEntry) -> String {
    let mut line = String::with_capacity(96 + entry.message.len());
    let _ = write!(
        line,
        "BATTLE subsystem={} level={} event={} seq={}",
        crate::routes::sanitize_log_token(&entry.subsystem),
        crate::routes::sanitize_log_token(&entry.level),
        crate::routes::sanitize_log_token(&entry.event),
        entry.seq
    );
    for (key, value) in &entry.fields {
        let safe_key = crate::routes::sanitize_log_token(key);
        match value {
            Value::String(text) => {
                let _ = write!(line, " {safe_key}={text:?}");
            }
            other => {
                let _ = write!(line, " {safe_key}={other}");
            }
        }
    }
    if !entry.message.is_empty() {
        let _ = write!(line, " message={:?}", entry.message);
    }
    line
}
