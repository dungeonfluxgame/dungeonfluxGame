//! Persistent daily cost ledger for text-to-speech and music generation, with a configurable
//! daily TTS budget cap (default `$20.00`).
//!
//! Every monetary amount is exact integer `micro_dollars` (`1_000_000` = `$1.00`), matching
//! `planning/pricing-and-costs.md` and `broker::ledger`. The ledger is keyed by UTC date
//! (`YYYY-MM-DD`) and written atomically via [`crate::atomic_file::write_atomically`] so process
//! restarts preserve today's spend.
//!
//! Environment variables:
//! - `DF_TTS_DAILY_BUDGET_USD`: daily TTS spend limit in USD (default `20.00`).
//! - `DF_TTS_USD_PER_1K_CHARS`: TTS rate in USD per 1,000 characters (default `0.15`, matching
//!   ElevenLabs Flash v2.5 list pricing).
//! - `DF_MUSIC_USD_PER_MINUTE`: music generation rate in USD per generated minute (default `0.60`,
//!   i.e., `$0.01`/second).
//! - `DF_AUDIO_LEDGER_PATH`: optional path to the ledger JSON file (defaults to
//!   `<playground-assets>/audio-spend.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::atomic_file::write_atomically;

/// One US dollar in micro-dollars (re-exported from `df_types`).
pub use df_types::MICRO_DOLLARS_PER_DOLLAR;
/// Default daily TTS budget: `$20.00`.
pub const DEFAULT_TTS_DAILY_BUDGET_MICRO_DOLLARS: u64 = 20 * MICRO_DOLLARS_PER_DOLLAR;
/// Default TTS rate: `$0.15` per 1,000 characters (`150` micro-dollars/character).
pub const DEFAULT_TTS_MICRO_DOLLARS_PER_CHAR: u64 = 150;
/// ElevenLabs `eleven_v3` TTS rate: `$0.08` per 1,000 characters (`80` micro-dollars/character).
pub const ELEVEN_V3_TTS_MICRO_DOLLARS_PER_CHAR: u64 = 80;
/// Default music generation rate: `$0.60` per minute (`10_000` micro-dollars/second).
pub const DEFAULT_MUSIC_MICRO_DOLLARS_PER_SECOND: u64 = 10_000;

/// Environment variable overriding the daily TTS budget in USD (default `20.00`).
pub const TTS_DAILY_BUDGET_VARIABLE: &str = "DF_TTS_DAILY_BUDGET_USD";
/// Environment variable overriding the TTS rate in USD per 1,000 characters (default `0.15`).
pub const TTS_RATE_VARIABLE: &str = "DF_TTS_USD_PER_1K_CHARS";
/// Environment variable overriding the music rate in USD per minute (default `0.60`).
pub const MUSIC_RATE_VARIABLE: &str = "DF_MUSIC_USD_PER_MINUTE";
/// Environment variable overriding the ledger file path.
pub const AUDIO_LEDGER_PATH_VARIABLE: &str = "DF_AUDIO_LEDGER_PATH";

/// Default file name inside the playground assets directory.
pub const DEFAULT_LEDGER_FILE_NAME: &str = "audio-spend.json";

/// One UTC day's TTS and music spend totals.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyAudioSpend {
    pub tts_requests: u64,
    pub tts_characters: u64,
    pub tts_spent_micro_dollars: u64,
    pub tts_budget_blocked: u64,
    pub music_generations: u64,
    pub music_seconds_generated: u64,
    pub music_spent_micro_dollars: u64,
    pub music_cache_hits: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
struct PersistedAudioLedger {
    days: BTreeMap<String, DailyAudioSpend>,
}

/// Snapshot of today's audio spend and budget status, returned by `GET /dev/speech/spend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSpendReport {
    pub date: String,
    pub tts_daily_budget_micro_dollars: u64,
    pub tts_spent_micro_dollars: u64,
    pub tts_remaining_micro_dollars: u64,
    pub tts_requests: u64,
    pub tts_characters: u64,
    pub tts_budget_blocked: u64,
    pub tts_micro_dollars_per_char: u64,
    pub music_generations: u64,
    pub music_seconds_generated: u64,
    pub music_spent_micro_dollars: u64,
    pub music_cache_hits: u64,
    pub music_micro_dollars_per_second: u64,
    pub total_spent_micro_dollars: u64,
}

/// Refusal returned when the next TTS call would exceed the daily TTS budget cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetExceeded {
    pub spent_micro_dollars: u64,
    pub budget_micro_dollars: u64,
    pub requested_micro_dollars: u64,
}

/// Outcome returned when a reserved TTS call is committed to the ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TtsRecorded {
    pub characters: u64,
    pub cost_micro_dollars: u64,
    pub today_tts_micro_dollars: u64,
    pub budget_micro_dollars: u64,
}

/// Outcome returned when a live music generation is recorded in the ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicRecorded {
    pub length_seconds: u64,
    pub cost_micro_dollars: u64,
    pub today_music_micro_dollars: u64,
}

struct LedgerState {
    persisted: PersistedAudioLedger,
    revision: u64,
    tts_daily_budget_micro_dollars: u64,
    tts_micro_dollars_per_char: u64,
    music_micro_dollars_per_second: u64,
    /// Micro-dollars reserved by in-flight TTS calls for the given UTC date so concurrent
    /// requests cannot slip past the daily cap.
    in_flight_tts_by_day: BTreeMap<String, u64>,
    /// Set when an existing ledger file on disk could not be read or parsed; causes the ledger to
    /// fail closed (blocking paid audio and refusing to clobber the corrupt file).
    corrupt_reason: Option<String>,
}

impl LedgerState {
    fn next_snapshot_if_writable(&mut self) -> Option<(u64, PersistedAudioLedger)> {
        if self.corrupt_reason.is_some() {
            return None;
        }
        self.revision = self.revision.saturating_add(1);
        Some((self.revision, self.persisted.clone()))
    }
}

struct AudioPersistSlot {
    pending: Option<(u64, PersistedAudioLedger)>,
    latest_revision: u64,
    writer_active: bool,
}

/// Serialized, coalescing background persistence queue for `audio-spend.json` so `serde_json` +
/// `write_atomically` (`fsync`) never hold `AudioCostLedger::state`, never block Tokio worker
/// threads, and never allow an older snapshot revision to overwrite a newer revision on disk.
struct AudioPersistQueue {
    path: PathBuf,
    slot: Mutex<AudioPersistSlot>,
    /// Serializes disk writes and records the highest revision attempted/written.
    io_lock: Mutex<u64>,
}

impl AudioPersistQueue {
    fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            slot: Mutex::new(AudioPersistSlot {
                pending: None,
                latest_revision: 0,
                writer_active: false,
            }),
            io_lock: Mutex::new(0),
        })
    }

    fn write_snapshot(&self, revision: u64, persisted: &PersistedAudioLedger) {
        let mut last_written = self.io_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if revision <= *last_written {
            return;
        }
        match save_ledger(&self.path, persisted) {
            Ok(()) => {
                *last_written = revision;
            }
            Err(error) => {
                df_observe::record_audit_line(
                    "AUDIO_COST",
                    format!(
                        "AUDIO_COST persist_failed revision={revision} error_kind={:?}",
                        error.kind()
                    ),
                );
            }
        }
    }

    fn schedule(self: &Arc<Self>, revision: u64, persisted: PersistedAudioLedger) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let spawn_writer = {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if revision <= slot.latest_revision {
                    return;
                }
                slot.latest_revision = revision;
                slot.pending = Some((revision, persisted));
                if slot.writer_active {
                    false
                } else {
                    slot.writer_active = true;
                    true
                }
            };
            if spawn_writer {
                let queue = Arc::clone(self);
                handle.spawn_blocking(move || queue.drain_loop());
            }
        } else {
            {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if revision <= slot.latest_revision {
                    return;
                }
                slot.latest_revision = revision;
            }
            self.write_snapshot(revision, &persisted);
        }
    }

    fn drain_loop(&self) {
        loop {
            let (revision, next) = {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                match slot.pending.take() {
                    Some(entry) => entry,
                    None => {
                        slot.writer_active = false;
                        return;
                    }
                }
            };
            self.write_snapshot(revision, &next);
        }
    }
}

/// Thread-safe, disk-persisted daily cost ledger for TTS and music generation.
pub struct AudioCostLedger {
    state: Mutex<LedgerState>,
    persist: Arc<AudioPersistQueue>,
}

fn tts_rate_per_char_ceil(per_1k_micro_dollars: u64) -> u64 {
    per_1k_micro_dollars.div_ceil(1_000)
}

/// Supplier TTS rate in micro-dollars per character for `model`, returning
/// [`ELEVEN_V3_TTS_MICRO_DOLLARS_PER_CHAR`] for `eleven_v3` and `default_micro_dollars_per_char`
/// for all other models.
pub fn tts_rate_for_model(model: &str, default_micro_dollars_per_char: u64) -> u64 {
    if model == df_providers::ELEVEN_V3_TTS_MODEL {
        ELEVEN_V3_TTS_MICRO_DOLLARS_PER_CHAR
    } else {
        default_micro_dollars_per_char
    }
}

/// Default supplier TTS cost in micro-dollars for `characters` synthesized by `model`.
pub fn tts_cost_for_model(model: &str, characters: u64) -> u64 {
    characters.saturating_mul(tts_rate_for_model(
        model,
        DEFAULT_TTS_MICRO_DOLLARS_PER_CHAR,
    ))
}

fn music_rate_per_sec_ceil(per_min_micro_dollars: u64) -> u64 {
    per_min_micro_dollars.div_ceil(60)
}

impl AudioCostLedger {
    /// Builds a ledger from environment configuration, defaulting its file to
    /// `default_directory/audio-spend.json` when `DF_AUDIO_LEDGER_PATH` is unset.
    pub fn from_environment(default_directory: &Path) -> Self {
        let path = crate::environment::path(AUDIO_LEDGER_PATH_VARIABLE)
            .unwrap_or_else(|| default_directory.join(DEFAULT_LEDGER_FILE_NAME));
        let budget = crate::environment::text(TTS_DAILY_BUDGET_VARIABLE)
            .and_then(|value| parse_usd_to_micro_dollars(&value))
            .unwrap_or(DEFAULT_TTS_DAILY_BUDGET_MICRO_DOLLARS);
        let tts_per_char = crate::environment::text(TTS_RATE_VARIABLE)
            .and_then(|value| parse_usd_to_micro_dollars(&value))
            .map(tts_rate_per_char_ceil)
            .unwrap_or(DEFAULT_TTS_MICRO_DOLLARS_PER_CHAR);
        let music_per_sec = crate::environment::text(MUSIC_RATE_VARIABLE)
            .and_then(|value| parse_usd_to_micro_dollars(&value))
            .map(music_rate_per_sec_ceil)
            .unwrap_or(DEFAULT_MUSIC_MICRO_DOLLARS_PER_SECOND);
        Self::open_with_rates(path, budget, tts_per_char, music_per_sec)
    }

    /// Opens (or initializes) a ledger at `path` with explicit rates and daily TTS budget.
    ///
    /// A missing file (`NotFound`) initializes cleanly at `$0`. If `path` already exists on disk
    /// and cannot be read or parsed, the ledger fails closed and records an audit error instead of
    /// resetting daily spend to `$0`.
    pub fn open_with_rates(
        path: PathBuf,
        tts_daily_budget_micro_dollars: u64,
        tts_micro_dollars_per_char: u64,
        music_micro_dollars_per_second: u64,
    ) -> Self {
        let (persisted, corrupt_reason) = match load_ledger(&path) {
            LoadLedgerOutcome::Loaded(ledger) => (ledger, None),
            LoadLedgerOutcome::Missing => (PersistedAudioLedger::default(), None),
            LoadLedgerOutcome::Corrupt(reason) => {
                df_observe::record_audit_line(
                    "AUDIO_COST",
                    format!(
                        "AUDIO_COST ledger_corrupt path={} action=fail_closed detail={reason:?}",
                        path.display()
                    ),
                );
                (PersistedAudioLedger::default(), Some(reason))
            }
        };
        Self {
            state: Mutex::new(LedgerState {
                persisted,
                revision: 0,
                tts_daily_budget_micro_dollars,
                tts_micro_dollars_per_char,
                music_micro_dollars_per_second,
                in_flight_tts_by_day: BTreeMap::new(),
                corrupt_reason,
            }),
            persist: AudioPersistQueue::new(path),
        }
    }

    /// Whether the backing ledger file was corrupt or unreadable on startup (fail-closed state).
    pub fn is_corrupt(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .corrupt_reason
            .is_some()
    }

    /// The corruption error message if the ledger failed closed on load.
    pub fn corrupt_reason(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .corrupt_reason
            .clone()
    }

    /// The path on disk where this ledger persists its daily totals.
    pub fn path(&self) -> &Path {
        &self.persist.path
    }

    /// Overrides the daily TTS budget (in micro-dollars) on this ledger instance.
    pub fn set_tts_daily_budget_micro_dollars(&self, budget_micro_dollars: u64) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.tts_daily_budget_micro_dollars = budget_micro_dollars;
    }

    /// Checks and reserves budget for a live TTS synthesis of `characters` characters.
    ///
    /// If `today_spent + in_flight + estimated_cost > daily_budget`, increments
    /// `tts_budget_blocked`, persists, and returns `Err(BudgetExceeded)` before any paid provider
    /// call is made.
    pub fn reserve_tts(
        self: &Arc<Self>,
        characters: u64,
    ) -> Result<TtsReservation, BudgetExceeded> {
        self.reserve_tts_on(&today_utc(), characters)
    }

    /// Checks and reserves budget for a live TTS synthesis of `characters` using `model`'s rate.
    pub fn reserve_tts_for_model(
        self: &Arc<Self>,
        model: &str,
        characters: u64,
    ) -> Result<TtsReservation, BudgetExceeded> {
        self.reserve_tts_for_model_on(&today_utc(), model, characters)
    }

    pub(crate) fn reserve_tts_on(
        self: &Arc<Self>,
        date: &str,
        characters: u64,
    ) -> Result<TtsReservation, BudgetExceeded> {
        self.reserve_tts_with_model_on(date, None, characters)
    }

    pub(crate) fn reserve_tts_for_model_on(
        self: &Arc<Self>,
        date: &str,
        model: &str,
        characters: u64,
    ) -> Result<TtsReservation, BudgetExceeded> {
        self.reserve_tts_with_model_on(date, Some(model), characters)
    }

    fn reserve_tts_with_model_on(
        self: &Arc<Self>,
        date: &str,
        model: Option<&str>,
        characters: u64,
    ) -> Result<TtsReservation, BudgetExceeded> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let rate = model.map_or(guard.tts_micro_dollars_per_char, |model| {
            tts_rate_for_model(model, guard.tts_micro_dollars_per_char)
        });
        let requested = characters.saturating_mul(rate);
        let budget = guard.tts_daily_budget_micro_dollars;
        if guard.corrupt_reason.is_some() {
            let entry = guard.persisted.days.entry(date.to_owned()).or_default();
            entry.tts_budget_blocked = entry.tts_budget_blocked.saturating_add(1);
            return Err(BudgetExceeded {
                spent_micro_dollars: budget,
                budget_micro_dollars: budget,
                requested_micro_dollars: requested,
            });
        }
        let spent = guard
            .persisted
            .days
            .get(date)
            .map_or(0, |day| day.tts_spent_micro_dollars);
        let in_flight = guard.in_flight_tts_by_day.get(date).copied().unwrap_or(0);
        let projected = spent.saturating_add(in_flight).saturating_add(requested);
        if projected > budget {
            let entry = guard.persisted.days.entry(date.to_owned()).or_default();
            entry.tts_budget_blocked = entry.tts_budget_blocked.saturating_add(1);
            let pending = guard.next_snapshot_if_writable();
            drop(guard);
            if let Some((revision, snapshot)) = pending {
                self.persist.schedule(revision, snapshot);
            }
            return Err(BudgetExceeded {
                spent_micro_dollars: spent.saturating_add(in_flight),
                budget_micro_dollars: budget,
                requested_micro_dollars: requested,
            });
        }
        *guard
            .in_flight_tts_by_day
            .entry(date.to_owned())
            .or_insert(0) = in_flight.saturating_add(requested);
        Ok(TtsReservation {
            ledger: Arc::clone(self),
            date: date.to_owned(),
            characters,
            reserved_micro_dollars: requested,
            committed: false,
        })
    }

    /// Records a live music generation of `length_seconds` seconds and persists today's totals.
    pub fn record_music_generation(&self, length_seconds: u32) -> MusicRecorded {
        self.record_music_generation_on(&today_utc(), length_seconds)
    }

    pub(crate) fn record_music_generation_on(
        &self,
        date: &str,
        length_seconds: u32,
    ) -> MusicRecorded {
        let (seconds, cost, today_music, pending) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let seconds = u64::from(length_seconds);
            let cost = seconds.saturating_mul(guard.music_micro_dollars_per_second);
            let entry = guard.persisted.days.entry(date.to_owned()).or_default();
            entry.music_generations = entry.music_generations.saturating_add(1);
            entry.music_seconds_generated = entry.music_seconds_generated.saturating_add(seconds);
            entry.music_spent_micro_dollars = entry.music_spent_micro_dollars.saturating_add(cost);
            let today_music = entry.music_spent_micro_dollars;
            let pending = guard.next_snapshot_if_writable();
            (seconds, cost, today_music, pending)
        };
        if let Some((revision, snapshot)) = pending {
            self.persist.schedule(revision, snapshot);
        }
        MusicRecorded {
            length_seconds: seconds,
            cost_micro_dollars: cost,
            today_music_micro_dollars: today_music,
        }
    }

    /// Records a music cache hit (library reuse or prompt-cache reuse) and persists.
    pub fn record_music_cache_hit(&self) -> u64 {
        self.record_music_cache_hit_on(&today_utc())
    }

    pub(crate) fn record_music_cache_hit_on(&self, date: &str) -> u64 {
        let (hits, pending) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = guard.persisted.days.entry(date.to_owned()).or_default();
            entry.music_cache_hits = entry.music_cache_hits.saturating_add(1);
            let hits = entry.music_cache_hits;
            let pending = guard.next_snapshot_if_writable();
            (hits, pending)
        };
        if let Some((revision, snapshot)) = pending {
            self.persist.schedule(revision, snapshot);
        }
        hits
    }

    /// Returns today's spend and budget report.
    pub fn today_report(&self) -> AudioSpendReport {
        self.report_on(&today_utc())
    }

    pub(crate) fn report_on(&self, date: &str) -> AudioSpendReport {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let day = guard.persisted.days.get(date).cloned().unwrap_or_default();
        let budget = guard.tts_daily_budget_micro_dollars;
        let remaining = if guard.corrupt_reason.is_some() {
            0
        } else {
            budget.saturating_sub(day.tts_spent_micro_dollars)
        };
        let total = day
            .tts_spent_micro_dollars
            .saturating_add(day.music_spent_micro_dollars);
        AudioSpendReport {
            date: date.to_owned(),
            tts_daily_budget_micro_dollars: budget,
            tts_spent_micro_dollars: day.tts_spent_micro_dollars,
            tts_remaining_micro_dollars: remaining,
            tts_requests: day.tts_requests,
            tts_characters: day.tts_characters,
            tts_budget_blocked: day.tts_budget_blocked,
            tts_micro_dollars_per_char: guard.tts_micro_dollars_per_char,
            music_generations: day.music_generations,
            music_seconds_generated: day.music_seconds_generated,
            music_spent_micro_dollars: day.music_spent_micro_dollars,
            music_cache_hits: day.music_cache_hits,
            music_micro_dollars_per_second: guard.music_micro_dollars_per_second,
            total_spent_micro_dollars: total,
        }
    }

    fn release_in_flight(&self, date: &str, reserved_micro_dollars: u64) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = guard.in_flight_tts_by_day.get_mut(date) {
            *current = current.saturating_sub(reserved_micro_dollars);
            if *current == 0 {
                guard.in_flight_tts_by_day.remove(date);
            }
        }
    }

    fn commit_tts(
        &self,
        date: &str,
        characters: u64,
        reserved_micro_dollars: u64,
        model: Option<&str>,
    ) -> TtsRecorded {
        let (cost_micro_dollars, today_tts, budget, pending) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(current) = guard.in_flight_tts_by_day.get_mut(date) {
                *current = current.saturating_sub(reserved_micro_dollars);
                if *current == 0 {
                    guard.in_flight_tts_by_day.remove(date);
                }
            }
            let cost_micro_dollars = model.map_or(reserved_micro_dollars, |model| {
                characters
                    .saturating_mul(tts_rate_for_model(model, guard.tts_micro_dollars_per_char))
            });
            let budget = guard.tts_daily_budget_micro_dollars;
            let entry = guard.persisted.days.entry(date.to_owned()).or_default();
            entry.tts_requests = entry.tts_requests.saturating_add(1);
            entry.tts_characters = entry.tts_characters.saturating_add(characters);
            entry.tts_spent_micro_dollars = entry
                .tts_spent_micro_dollars
                .saturating_add(cost_micro_dollars);
            let today_tts = entry.tts_spent_micro_dollars;
            let pending = guard.next_snapshot_if_writable();
            (cost_micro_dollars, today_tts, budget, pending)
        };
        if let Some((revision, snapshot)) = pending {
            self.persist.schedule(revision, snapshot);
        }
        TtsRecorded {
            characters,
            cost_micro_dollars,
            today_tts_micro_dollars: today_tts,
            budget_micro_dollars: budget,
        }
    }
}

/// RAII budget reservation for one in-flight TTS call.
///
/// Call [`Self::commit`] once the provider succeeds. If dropped without committing (e.g. provider
/// error or cancellation), the in-flight reservation is released cleanly without charging.
pub struct TtsReservation {
    ledger: Arc<AudioCostLedger>,
    date: String,
    characters: u64,
    reserved_micro_dollars: u64,
    committed: bool,
}

impl TtsReservation {
    /// Commits the reserved spend to the persistent daily ledger.
    pub fn commit(mut self) -> TtsRecorded {
        self.committed = true;
        self.ledger.commit_tts(
            &self.date,
            self.characters,
            self.reserved_micro_dollars,
            None,
        )
    }

    /// Commits the actual spend for `model` (releasing the original reservation amount).
    pub fn commit_for_model(mut self, model: &str) -> TtsRecorded {
        self.committed = true;
        self.ledger.commit_tts(
            &self.date,
            self.characters,
            self.reserved_micro_dollars,
            Some(model),
        )
    }
}

impl Drop for TtsReservation {
    fn drop(&mut self) {
        if !self.committed {
            self.ledger
                .release_in_flight(&self.date, self.reserved_micro_dollars);
        }
    }
}

/// Parses a non-negative decimal USD string (e.g. `"20"`, `"20.0"`, `"0.15"`, `"$12.50"`) into
/// exact integer micro-dollars without floating-point rounding.
pub fn parse_usd_to_micro_dollars(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().strip_prefix('$').unwrap_or(raw.trim()).trim();
    if trimmed.is_empty() {
        return None;
    }
    let (whole_str, frac_str) = match trimmed.split_once('.') {
        Some((whole, frac)) => (whole, frac),
        None => (trimmed, ""),
    };
    if frac_str.contains('.') {
        return None;
    }
    if whole_str.is_empty() && frac_str.is_empty() {
        return None;
    }
    if !whole_str.bytes().all(|b| b.is_ascii_digit())
        || !frac_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let whole: u64 = if whole_str.is_empty() {
        0
    } else {
        whole_str.parse().ok()?
    };
    let mut frac_micro: u64 = 0;
    let mut scale: u64 = 100_000;
    for byte in frac_str.bytes().take(6) {
        frac_micro = frac_micro.checked_add(u64::from(byte - b'0') * scale)?;
        scale /= 10;
    }
    whole
        .checked_mul(MICRO_DOLLARS_PER_DOLLAR)?
        .checked_add(frac_micro)
}

/// Formats `micro_dollars` as USD with 4 decimal places (e.g. `$20.0000`, `$0.0150`).
pub fn format_usd(micro_dollars: u64) -> String {
    let dollars = micro_dollars / MICRO_DOLLARS_PER_DOLLAR;
    let sub_ten_thousandths = (micro_dollars % MICRO_DOLLARS_PER_DOLLAR) / 100;
    format!("${dollars}.{sub_ten_thousandths:04}")
}

/// Current UTC date as `YYYY-MM-DD`.
pub fn today_utc() -> String {
    utc_date_string(SystemTime::now())
}

/// Converts a `SystemTime` to a UTC `YYYY-MM-DD` string using Howard Hinnant's civil-from-days
/// algorithm (exact for all proleptic Gregorian dates, zero external dependencies).
pub fn utc_date_string(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

enum LoadLedgerOutcome {
    Loaded(PersistedAudioLedger),
    Missing,
    Corrupt(String),
}

fn load_ledger(path: &Path) -> LoadLedgerOutcome {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<PersistedAudioLedger>(&bytes) {
            Ok(ledger) => LoadLedgerOutcome::Loaded(ledger),
            Err(error) => LoadLedgerOutcome::Corrupt(format!("invalid ledger json: {error}")),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => LoadLedgerOutcome::Missing,
        Err(error) => LoadLedgerOutcome::Corrupt(format!("unreadable ledger file: {error}")),
    }
}

fn save_ledger(path: &Path, ledger: &PersistedAudioLedger) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(DEFAULT_LEDGER_FILE_NAME);
    let bytes = serde_json::to_vec_pretty(ledger)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomically(parent, file_name, &bytes)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn parses_usd_strings_to_exact_micro_dollars() {
        assert_eq!(parse_usd_to_micro_dollars("20"), Some(20_000_000));
        assert_eq!(parse_usd_to_micro_dollars("20.0"), Some(20_000_000));
        assert_eq!(parse_usd_to_micro_dollars("$20.00"), Some(20_000_000));
        assert_eq!(parse_usd_to_micro_dollars("0.15"), Some(150_000));
        assert_eq!(parse_usd_to_micro_dollars(".5"), Some(500_000));
        assert_eq!(parse_usd_to_micro_dollars("0.000123"), Some(123));
        assert_eq!(parse_usd_to_micro_dollars(""), None);
        assert_eq!(parse_usd_to_micro_dollars("-5"), None);
        assert_eq!(parse_usd_to_micro_dollars("abc"), None);
        assert_eq!(parse_usd_to_micro_dollars("1.2.3"), None);
    }

    #[test]
    fn formats_utc_dates_accurately() {
        assert_eq!(utc_date_string(UNIX_EPOCH), "1970-01-01");
        // 2026-12-08T00:00:00Z = 20795 days * 86400
        let dec_8_2026 = UNIX_EPOCH + Duration::from_secs(20_795 * 86_400);
        assert_eq!(utc_date_string(dec_8_2026), "2026-12-08");
    }

    #[test]
    fn enforces_daily_tts_budget_and_persists_across_reload() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        // Budget = $0.0300 (30,000 micro-dollars), rate = 150 micro-dollars/char -> 200 chars max.
        let ledger = Arc::new(AudioCostLedger::open_with_rates(
            path.clone(),
            30_000,
            150,
            10_000,
        ));

        // 150 chars = 22,500 micro-dollars -> allowed.
        let r1 = ledger.reserve_tts_on("2026-12-08", 150).unwrap();
        let rec1 = r1.commit();
        assert_eq!(rec1.cost_micro_dollars, 22_500);
        assert_eq!(rec1.today_tts_micro_dollars, 22_500);

        // Next 60 chars = 9,000 micro-dollars -> 31,500 > 30,000 -> blocked!
        let err = ledger.reserve_tts_on("2026-12-08", 60).err().unwrap();
        assert_eq!(
            err,
            BudgetExceeded {
                spent_micro_dollars: 22_500,
                budget_micro_dollars: 30_000,
                requested_micro_dollars: 9_000,
            }
        );

        // 50 chars = 7,500 micro-dollars -> exactly 30,000 -> allowed!
        let r2 = ledger.reserve_tts_on("2026-12-08", 50).unwrap();
        let rec2 = r2.commit();
        assert_eq!(rec2.today_tts_micro_dollars, 30_000);

        // Reload from disk: spend and block count persist, and even 1 char is blocked.
        let reloaded = Arc::new(AudioCostLedger::open_with_rates(path, 30_000, 150, 10_000));
        let report = reloaded.report_on("2026-12-08");
        assert_eq!(report.tts_requests, 2);
        assert_eq!(report.tts_characters, 200);
        assert_eq!(report.tts_spent_micro_dollars, 30_000);
        assert_eq!(report.tts_remaining_micro_dollars, 0);
        assert_eq!(report.tts_budget_blocked, 1);

        assert!(reloaded.reserve_tts_on("2026-12-08", 1).is_err());

        // Next day starts fresh.
        let next_day = reloaded.reserve_tts_on("2026-12-09", 100).unwrap();
        let rec_next = next_day.commit();
        assert_eq!(rec_next.today_tts_micro_dollars, 15_000);
    }

    #[test]
    fn dropped_reservation_releases_in_flight_budget() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        let ledger = Arc::new(AudioCostLedger::open_with_rates(path, 15_000, 150, 10_000));

        // Reserve full 100 chars (15,000 micro-dollars).
        let reservation = ledger.reserve_tts_on("2026-12-08", 100).unwrap();
        // Concurrent request sees in-flight reservation and is blocked.
        assert!(ledger.reserve_tts_on("2026-12-08", 1).is_err());
        // Drop without committing (simulates provider failure/cancel).
        drop(reservation);
        // Budget is free again.
        let retry = ledger.reserve_tts_on("2026-12-08", 100).unwrap();
        retry.commit();
        assert_eq!(
            ledger.report_on("2026-12-08").tts_spent_micro_dollars,
            15_000
        );
    }

    #[test]
    fn tracks_music_generations_and_cache_hits() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        let ledger = AudioCostLedger::open_with_rates(path.clone(), 20_000_000, 150, 10_000);

        let recorded = ledger.record_music_generation_on("2026-12-08", 60);
        assert_eq!(recorded.cost_micro_dollars, 600_000);
        assert_eq!(ledger.record_music_cache_hit_on("2026-12-08"), 1);
        assert_eq!(ledger.record_music_cache_hit_on("2026-12-08"), 2);

        let reloaded = AudioCostLedger::open_with_rates(path, 20_000_000, 150, 10_000);
        let report = reloaded.report_on("2026-12-08");
        assert_eq!(report.music_generations, 1);
        assert_eq!(report.music_seconds_generated, 60);
        assert_eq!(report.music_spent_micro_dollars, 600_000);
        assert_eq!(report.music_cache_hits, 2);
        assert_eq!(report.total_spent_micro_dollars, 600_000);
    }

    #[test]
    fn corrupt_ledger_fails_closed_without_resetting_budget_or_clobbering_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        std::fs::write(&path, b"{not valid json").unwrap();

        let ledger = Arc::new(AudioCostLedger::open_with_rates(
            path.clone(),
            20_000_000,
            150,
            10_000,
        ));
        assert!(ledger.is_corrupt());
        assert!(ledger.corrupt_reason().is_some());
        assert_eq!(
            ledger.report_on("2026-12-08").tts_remaining_micro_dollars,
            0
        );
        assert!(
            ledger.reserve_tts_on("2026-12-08", 1).is_err(),
            "corrupt ledger must fail closed on TTS reservations"
        );
        // Corrupt file on disk must not be overwritten with a fresh $0 ledger.
        assert_eq!(std::fs::read(&path).unwrap(), b"{not valid json");

        // Missing file still starts fresh and allows reservations.
        let missing_path = dir.path().join("fresh-audio-spend.json");
        let fresh = Arc::new(AudioCostLedger::open_with_rates(
            missing_path,
            20_000_000,
            150,
            10_000,
        ));
        assert!(!fresh.is_corrupt());
        assert!(fresh.reserve_tts_on("2026-12-08", 10).is_ok());
    }

    #[test]
    fn rate_division_uses_ceiling_to_prevent_zero_truncation_or_underbilling() {
        // Sub-1000 micro-USD per 1k chars ($0.0005 / 1k chars) must never truncate to 0.
        assert_eq!(tts_rate_per_char_ceil(500), 1);
        assert_eq!(tts_rate_per_char_ceil(1_001), 2);
        assert_eq!(tts_rate_per_char_ceil(150_000), 150);
        assert_eq!(tts_rate_per_char_ceil(0), 0);

        // Non-divisible per-minute music rate ($0.50/min = 500,000 micro-USD/min) rounds up.
        assert_eq!(music_rate_per_sec_ceil(1), 1);
        assert_eq!(music_rate_per_sec_ceil(500_000), 8_334);
        assert_eq!(music_rate_per_sec_ceil(600_000), 10_000);
        assert_eq!(music_rate_per_sec_ceil(0), 0);
    }

    #[test]
    fn out_of_order_audio_persist_schedule_never_overwrites_newer_revision() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        let queue = AudioPersistQueue::new(path.clone());

        let mut rev1 = PersistedAudioLedger::default();
        rev1.days.insert(
            "2026-12-10".to_owned(),
            DailyAudioSpend {
                tts_spent_micro_dollars: 10_000,
                ..DailyAudioSpend::default()
            },
        );
        let mut rev2 = PersistedAudioLedger::default();
        rev2.days.insert(
            "2026-12-10".to_owned(),
            DailyAudioSpend {
                tts_spent_micro_dollars: 25_000,
                ..DailyAudioSpend::default()
            },
        );

        queue.schedule(2, rev2);
        queue.schedule(1, rev1.clone());
        queue.write_snapshot(1, &rev1);

        let LoadLedgerOutcome::Loaded(on_disk) = load_ledger(&path) else {
            panic!("expected persisted audio ledger on disk");
        };
        assert_eq!(
            on_disk.days["2026-12-10"].tts_spent_micro_dollars, 25_000,
            "stale rev 1 must never overwrite rev 2 on disk"
        );
    }

    #[tokio::test]
    async fn async_out_of_order_audio_persist_schedule_never_overwrites_newer_revision() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        let queue = AudioPersistQueue::new(path.clone());

        let mut rev1 = PersistedAudioLedger::default();
        rev1.days.insert(
            "2026-12-10".to_owned(),
            DailyAudioSpend {
                tts_spent_micro_dollars: 10_000,
                ..DailyAudioSpend::default()
            },
        );
        let mut rev2 = PersistedAudioLedger::default();
        rev2.days.insert(
            "2026-12-10".to_owned(),
            DailyAudioSpend {
                tts_spent_micro_dollars: 25_000,
                ..DailyAudioSpend::default()
            },
        );

        {
            let _io = queue.io_lock.lock().unwrap();
            queue.schedule(2, rev2);
            queue.schedule(1, rev1.clone());
        }
        for _ in 0..100 {
            if !queue.slot.lock().unwrap().writer_active {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        queue.schedule(1, rev1);
        for _ in 0..100 {
            if !queue.slot.lock().unwrap().writer_active {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        let LoadLedgerOutcome::Loaded(on_disk) = load_ledger(&path) else {
            panic!("expected persisted audio ledger on disk");
        };
        assert_eq!(
            on_disk.days["2026-12-10"].tts_spent_micro_dollars, 25_000,
            "stale rev 1 must never overwrite rev 2 on disk in async AudioPersistQueue"
        );
    }

    #[test]
    fn tts_cost_for_model_uses_eleven_v3_rate_and_reconciles_on_fallback() {
        assert_eq!(
            tts_cost_for_model(df_providers::ELEVEN_V3_TTS_MODEL, 100),
            8_000
        );
        assert_eq!(
            tts_cost_for_model(df_providers::ELEVEN_TTS_MODEL, 100),
            15_000
        );

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("audio-spend.json");
        let ledger = Arc::new(AudioCostLedger::open_with_rates(path, 50_000, 150, 10_000));

        let v3_res = ledger
            .reserve_tts_for_model_on("2026-12-11", df_providers::ELEVEN_V3_TTS_MODEL, 100)
            .unwrap();
        let v3_rec = v3_res.commit_for_model(df_providers::ELEVEN_V3_TTS_MODEL);
        assert_eq!(v3_rec.cost_micro_dollars, 8_000);
        assert_eq!(v3_rec.today_tts_micro_dollars, 8_000);

        // Simulate eleven_v3 reservation falling back to eleven_flash_v2_5: charges 15_000.
        let fallback_res = ledger
            .reserve_tts_for_model_on("2026-12-11", df_providers::ELEVEN_V3_TTS_MODEL, 100)
            .unwrap();
        let fallback_rec = fallback_res.commit_for_model(df_providers::ELEVEN_TTS_MODEL);
        assert_eq!(fallback_rec.cost_micro_dollars, 15_000);
        assert_eq!(fallback_rec.today_tts_micro_dollars, 23_000);
    }
}
