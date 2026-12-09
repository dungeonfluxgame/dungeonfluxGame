//! The finisher's ledger (`artifacts/battle/finisher-ledger.json` by default): every clip asked
//! for, with its provider, estimated cost and outcome, and the totals. It decides the hour cap
//! and the spend cap. A call is recorded, and its cost counted, before it is sent, and a sent
//! call is never refunded. A ledger that cannot be read keeps the finisher off; one that cannot
//! be written stops further requests.
use std::collections::VecDeque;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use df_battlefield::finisher::FinisherReason;

/// The window the hour cap counts in, in milliseconds.
pub const HOUR_MS: u64 = 3_600_000;
/// The most entries kept; older ones are dropped, the totals stay (a dev bound).
pub const MAXIMUM_ENTRIES: usize = 100_000;

/// What became of a clip asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerStatus {
    /// Sent, with no answer yet (or none ever, if the host stopped).
    Requested,
    Ready,
    Failed,
}

/// One clip asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    /// When it was asked for, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    pub clip: String,
    pub level: String,
    /// `fake` or `fal`.
    pub provider: String,
    pub model: String,
    pub seconds: u32,
    pub cost_micro_dollars: u64,
    pub status: LedgerStatus,
    /// How long the call took, once it ended.
    pub ms: Option<u64>,
}

/// The ledger as it is written.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    pub spent_micro_dollars: u64,
    pub requests: u64,
    pub cache_hits: u64,
    pub refusals: u64,
    pub entries: VecDeque<LedgerEntry>,
    /// Bumped by every change, so an older copy is never written over a newer one.
    #[serde(skip)]
    revision: u64,
}

/// What caps a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub most_per_hour: u32,
    pub spend_cap_micro_dollars: Option<u64>,
}

/// Why the ledger file could not be read or written.
#[derive(Debug)]
pub enum LedgerError {
    Read(std::io::Error),
    InvalidJson(serde_json::Error),
    Write(std::io::Error),
}

impl fmt::Display for LedgerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(formatter, "the ledger cannot be read: {error}"),
            Self::InvalidJson(error) => write!(formatter, "the ledger is not valid: {error}"),
            Self::Write(error) => write!(formatter, "the ledger cannot be written: {error}"),
        }
    }
}

impl std::error::Error for LedgerError {}

impl Ledger {
    /// The ledger at `path`; an empty one when there is no file yet.
    pub fn open(path: &Path) -> Result<Self, LedgerError> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(LedgerError::InvalidJson),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(LedgerError::Read(error)),
        }
    }

    /// Whether one more request of `cost_micro_dollars` at `now_ms` fits under `caps`.
    pub fn admit(
        &self,
        now_ms: u64,
        cost_micro_dollars: u64,
        caps: Caps,
    ) -> Result<(), FinisherReason> {
        if self.last_hour(now_ms) >= caps.most_per_hour as usize {
            return Err(FinisherReason::HourCap);
        }
        let spent = self.spent_micro_dollars.saturating_add(cost_micro_dollars);
        if caps.spend_cap_micro_dollars.is_some_and(|cap| spent > cap) {
            return Err(FinisherReason::SpendCap);
        }
        Ok(())
    }

    /// Records a request about to be sent; its cost counts from now on.
    pub fn record_request(&mut self, entry: LedgerEntry) {
        self.spent_micro_dollars = self
            .spent_micro_dollars
            .saturating_add(entry.cost_micro_dollars);
        self.requests += 1;
        self.entries.push_back(entry);
        while self.entries.len() > MAXIMUM_ENTRIES {
            self.entries.pop_front();
        }
        self.revision += 1;
    }

    /// Records the outcome of the newest request for `clip`.
    pub fn settle(&mut self, clip: &str, status: LedgerStatus, ms: u64) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .rev()
            .find(|entry| entry.clip == clip && entry.status == LedgerStatus::Requested)
        {
            entry.status = status;
            entry.ms = Some(ms);
            self.revision += 1;
        }
    }

    pub fn record_cache_hit(&mut self) {
        self.cache_hits += 1;
        self.revision += 1;
    }

    pub fn record_refusal(&mut self) {
        self.refusals += 1;
        self.revision += 1;
    }

    /// Requests asked for in the hour before `now_ms`.
    pub fn last_hour(&self, now_ms: u64) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.at_ms.saturating_add(HOUR_MS) > now_ms)
            .count()
    }

    /// This copy's revision and its file bytes.
    pub fn to_file(&self) -> (u64, Result<Vec<u8>, LedgerError>) {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| LedgerError::Write(std::io::Error::other(error)));
        (self.revision, bytes)
    }
}

/// Writes ledger `bytes` of `revision` to `path` (a temporary file, then a rename), unless
/// `written`, the newest revision on disk, is already newer. Blocking.
pub fn write_ledger(
    path: &Path,
    revision: u64,
    bytes: &[u8],
    written: &std::sync::Mutex<u64>,
) -> Result<(), LedgerError> {
    let mut newest = written
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if revision < *newest {
        return Ok(());
    }
    if let Some(folder) = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        std::fs::create_dir_all(folder).map_err(LedgerError::Write)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(LedgerError::Write)?;
    std::fs::rename(&temporary, path).map_err(LedgerError::Write)?;
    *newest = revision;
    Ok(())
}
