//! Canonical spend, session-pool budget gating, and profit-margin billing for `df-battle-host`
//! model calls (finisher video, battle narration LLM & TTS, and battle music composition).
//!
//! Uses `df_commerce::margin` (default 20.00% = `2_000` bps), dynamically configurable via
//! `DF_PROFIT_MARGIN_BPS`, MCP (`pricing_margin_get` / `pricing_margin_set`), or synchronized
//! from `df-table-host` via `POST /battle/pool/{level}`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use df_commerce::margin::{
    BilledCost, DEFAULT_PROFIT_MARGIN_BPS, MarginError, ModelKind, apply_profit_margin,
    validate_margin_bps,
};

/// Maximum completed battle spend records retained in memory (FIFO eviction).
pub const MAX_BATTLE_SPEND_RECORDS: usize = 512;

fn default_video_kind() -> ModelKind {
    ModelKind::Video
}

/// One completed battle model call billed via `df_commerce::margin`, exposed on
/// `GET /battle/spend/{level}` for `df-table-host` to deduct from the customer's session pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleSpendRecord {
    pub id: u64,
    #[serde(default = "default_video_kind")]
    pub kind: ModelKind,
    pub level: String,
    #[serde(default)]
    pub clip: String,
    #[serde(default)]
    pub tier: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_from: Option<String>,
    #[serde(default)]
    pub resolution_height_px: u32,
    #[serde(default)]
    pub duration_seconds: u32,
    pub supplier_micro_usd: u64,
    pub margin_bps: u32,
    pub margin_micro_usd: u64,
    pub billed_micro_usd: u64,
    pub timestamp_ms: u64,
}

/// Backwards-compatible alias for [`BattleSpendRecord`].
pub type VideoSpendRecord = BattleSpendRecord;

/// Reply payload for `GET /battle/spend/{level}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleSpendList {
    pub level: String,
    pub records: Vec<BattleSpendRecord>,
    /// Number of paid battle AI jobs currently in flight for `level` (finishers, narration, music).
    #[serde(default)]
    pub pending_count: usize,
}

/// Session pool budget pushed by `df-table-host` via `POST /battle/pool/{level}` so
/// `df-battle-host` enforces pre-call admission before firing outbound provider requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattlePoolBudget {
    pub enforced: bool,
    pub available_micro_usd: u64,
    #[serde(default)]
    pub profit_margin_bps: Option<u32>,
    /// Highest `BattleSpendRecord::id` already debited by `df-table-host` in `available_micro_usd`.
    #[serde(default)]
    pub synced_through_id: Option<u64>,
}

/// Refusal when a paid battle model call cannot be admitted against the synced session pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattlePoolRefusal {
    InsufficientPool {
        balance_micro_usd: u64,
        required_micro_usd: u64,
    },
}

impl std::fmt::Display for BattlePoolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InsufficientPool {
                balance_micro_usd,
                required_micro_usd,
            } => write!(
                formatter,
                "insufficient session pool balance: have {balance_micro_usd} micro-USD, \
                 need {required_micro_usd} micro-USD"
            ),
        }
    }
}

impl std::error::Error for BattlePoolRefusal {}

/// Input describing one completed (or post-egress billable) battle model call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleSpendCharge {
    pub kind: ModelKind,
    pub level: String,
    pub clip: String,
    pub tier: String,
    pub provider: String,
    pub model: String,
    pub fallback_from: Option<String>,
    pub resolution_height_px: u32,
    pub duration_seconds: u32,
    pub supplier_micro_usd: u64,
    pub timestamp_ms: u64,
}

#[derive(Debug, Default)]
struct LevelPoolState {
    enforced: bool,
    available_micro_usd: u64,
    profit_margin_bps: Option<u32>,
    spent_since_sync_micro_usd: u64,
    reserved_micro_usd: u64,
    pending_count: usize,
}

struct BattleSpendState {
    next_id: u64,
    records: VecDeque<BattleSpendRecord>,
    levels: BTreeMap<String, LevelPoolState>,
}

impl Default for BattleSpendState {
    fn default() -> Self {
        Self {
            next_id: 1,
            records: VecDeque::new(),
            levels: BTreeMap::new(),
        }
    }
}

/// Thread-safe spend and session-pool budget ledger shared by all `df-battle-host` AI callers
/// (finisher video, narration LLM + TTS, and battle music composition).
pub struct BattleSpendLedger {
    state: Mutex<BattleSpendState>,
}

impl Default for BattleSpendLedger {
    fn default() -> Self {
        Self::new()
    }
}

/// RAII reservation guard holding session-pool capacity and pending job count while a battle
/// model call is in flight. Automatically releases on drop if not committed.
pub struct BattleSpendGuard<'a> {
    ledger: &'a BattleSpendLedger,
    level: String,
    held_micro_usd: u64,
    active: bool,
}

impl BattleSpendGuard<'_> {
    /// Atomically releases the reservation hold, decrements `pending_count`, bills the actual
    /// supplier cost with the live profit margin, emits the `SPEND` audit line, and records the
    /// entry for `GET /battle/spend/{level}`.
    pub fn commit(mut self, charge: BattleSpendCharge) -> BattleSpendRecord {
        let mut state = self
            .ledger
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let margin_bps = state
            .levels
            .get(&charge.level)
            .and_then(|entry| entry.profit_margin_bps)
            .unwrap_or_else(profit_margin_bps);
        let billed = bill_and_log_with_margin(
            charge.kind.key(),
            &charge.provider,
            &charge.model,
            charge.supplier_micro_usd,
            margin_bps,
        );
        self.release_locked(&mut state);
        let id = state.next_id;
        state.next_id = state.next_id.saturating_add(1);
        let level_state = state.levels.entry(charge.level.clone()).or_default();
        level_state.spent_since_sync_micro_usd = level_state
            .spent_since_sync_micro_usd
            .saturating_add(billed.billed_micro_usd);
        let record = BattleSpendRecord {
            id,
            kind: charge.kind,
            level: charge.level,
            clip: charge.clip,
            tier: charge.tier,
            provider: charge.provider,
            model: charge.model,
            fallback_from: charge.fallback_from,
            resolution_height_px: charge.resolution_height_px,
            duration_seconds: charge.duration_seconds,
            supplier_micro_usd: billed.supplier_micro_usd,
            margin_bps: billed.margin_bps,
            margin_micro_usd: billed.margin_micro_usd,
            billed_micro_usd: billed.billed_micro_usd,
            timestamp_ms: charge.timestamp_ms,
        };
        state.records.push_back(record.clone());
        while state.records.len() > MAX_BATTLE_SPEND_RECORDS {
            state.records.pop_front();
        }
        record
    }

    /// Explicitly releases the reservation without recording a charge (for pre-egress refusals).
    pub fn release(mut self) {
        let mut state = self
            .ledger
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.release_locked(&mut state);
    }

    fn release_locked(&mut self, state: &mut BattleSpendState) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(level_state) = state.levels.get_mut(&self.level) {
            level_state.reserved_micro_usd = level_state
                .reserved_micro_usd
                .saturating_sub(self.held_micro_usd);
            level_state.pending_count = level_state.pending_count.saturating_sub(1);
        }
        self.held_micro_usd = 0;
    }
}

impl Drop for BattleSpendGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut state = self
                .ledger
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.release_locked(&mut state);
        }
    }
}

impl BattleSpendLedger {
    /// Creates an isolated battle spend ledger (used in tests and standalone hosts).
    pub fn new() -> Self {
        Self {
            state: Mutex::new(BattleSpendState::default()),
        }
    }

    /// Updates the synced session pool budget and enforcement flag for `level` (and optionally
    /// updates the level's synced profit margin when valid).
    pub fn update_pool_budget(&self, level: &str, budget: BattlePoolBudget) {
        let margin_bps = budget
            .profit_margin_bps
            .filter(|bps| validate_margin_bps(*bps).is_ok());
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let synced_through = budget.synced_through_id.unwrap_or(0);
        let unsynced_spent: u64 = state
            .records
            .iter()
            .filter(|rec| rec.level == level && rec.id > synced_through)
            .fold(0_u64, |acc, rec| acc.saturating_add(rec.billed_micro_usd));
        let entry = state.levels.entry(level.to_owned()).or_default();
        entry.enforced = budget.enforced;
        entry.available_micro_usd = budget.available_micro_usd;
        if let Some(bps) = margin_bps {
            entry.profit_margin_bps = Some(bps);
        }
        entry.spent_since_sync_micro_usd = unsynced_spent;
    }

    /// Reserves session pool capacity for an outbound battle model call on `level`.
    ///
    /// When pool enforcement is active for `level`, refuses calls whose estimated billed cost
    /// (including live profit margin) exceeds remaining synced pool capacity net of in-flight
    /// holds and unsynced charges.
    pub fn reserve(
        &self,
        level: &str,
        estimated_supplier_micro_usd: u64,
    ) -> Result<BattleSpendGuard<'_>, BattlePoolRefusal> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = state.levels.entry(level.to_owned()).or_default();
        let margin_bps = entry.profit_margin_bps.unwrap_or_else(profit_margin_bps);
        let billed = bill_cost(estimated_supplier_micro_usd, margin_bps);
        let remaining = entry
            .available_micro_usd
            .saturating_sub(entry.spent_since_sync_micro_usd)
            .saturating_sub(entry.reserved_micro_usd);
        if entry.enforced && remaining < billed.billed_micro_usd {
            return Err(BattlePoolRefusal::InsufficientPool {
                balance_micro_usd: remaining,
                required_micro_usd: billed.billed_micro_usd,
            });
        }
        entry.reserved_micro_usd = entry
            .reserved_micro_usd
            .saturating_add(billed.billed_micro_usd);
        entry.pending_count = entry.pending_count.saturating_add(1);
        Ok(BattleSpendGuard {
            ledger: self,
            level: level.to_owned(),
            held_micro_usd: billed.billed_micro_usd,
            active: true,
        })
    }

    /// Returns all completed spend records and active in-flight job count for `level`.
    pub fn records_for_level(&self, level: &str) -> BattleSpendList {
        self.records_for_level_after(level, None)
    }

    /// Returns completed spend records for `level` with `id > after_id` (or all records when
    /// `after_id` is `None`), together with the active in-flight job count for `level`.
    pub fn records_for_level_after(&self, level: &str, after_id: Option<u64>) -> BattleSpendList {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let cutoff = after_id.unwrap_or(0);
        let records = state
            .records
            .iter()
            .filter(|record| record.level == level && record.id > cutoff)
            .cloned()
            .collect();
        let pending_count = state
            .levels
            .get(level)
            .map_or(0, |entry| entry.pending_count);
        BattleSpendList {
            level: level.to_owned(),
            records,
            pending_count,
        }
    }
}

static PROCESS_LEDGER: OnceLock<Arc<BattleSpendLedger>> = OnceLock::new();

/// Process-wide shared [`BattleSpendLedger`] connecting `FinisherDirector`, `Narration`,
/// `MusicComposer`, and `GET /battle/spend/{level}` / `POST /battle/pool/{level}`.
pub fn ledger() -> Arc<BattleSpendLedger> {
    Arc::clone(PROCESS_LEDGER.get_or_init(|| Arc::new(BattleSpendLedger::new())))
}

/// Current Unix epoch time in milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Environment variable overriding the initial battle-host profit margin in basis points.
pub const PROFIT_MARGIN_BPS_VARIABLE: &str = "DF_PROFIT_MARGIN_BPS";

static LIVE_MARGIN_BPS: OnceLock<AtomicU32> = OnceLock::new();

fn margin_cell() -> &'static AtomicU32 {
    LIVE_MARGIN_BPS.get_or_init(|| {
        let initial = std::env::var(PROFIT_MARGIN_BPS_VARIABLE)
            .ok()
            .and_then(|raw| raw.trim().parse::<u32>().ok())
            .filter(|bps| validate_margin_bps(*bps).is_ok())
            .unwrap_or(DEFAULT_PROFIT_MARGIN_BPS);
        AtomicU32::new(initial)
    })
}

/// Current live profit margin in basis points (default `2_000` = 20.00%).
pub fn profit_margin_bps() -> u32 {
    margin_cell().load(Ordering::Relaxed)
}

/// Dynamically updates the battle-host profit margin (`0..=10_000` bps), returning the previous
/// value.
pub fn set_profit_margin_bps(margin_bps: u32) -> Result<u32, MarginError> {
    let validated = validate_margin_bps(margin_bps)?;
    Ok(margin_cell().swap(validated, Ordering::Relaxed))
}

fn bill_cost(supplier_micro_usd: u64, margin_bps: u32) -> BilledCost {
    // Fail closed on overflow so a saturating charge never drops profit margin or bypasses cap.
    apply_profit_margin(supplier_micro_usd, margin_bps).unwrap_or(BilledCost {
        supplier_micro_usd,
        margin_bps,
        margin_micro_usd: u64::MAX.saturating_sub(supplier_micro_usd),
        billed_micro_usd: u64::MAX,
    })
}

/// Computes billed cost with the current live profit margin and emits a structured `SPEND` audit
/// line (`SPEND kind=video|text|tts|music ...`).
pub fn bill_and_log(
    kind: &str,
    provider: &str,
    model: &str,
    supplier_micro_usd: u64,
) -> BilledCost {
    bill_and_log_with_margin(
        kind,
        provider,
        model,
        supplier_micro_usd,
        profit_margin_bps(),
    )
}

fn bill_and_log_with_margin(
    kind: &str,
    provider: &str,
    model: &str,
    supplier_micro_usd: u64,
    margin_bps: u32,
) -> BilledCost {
    let billed = bill_cost(supplier_micro_usd, margin_bps);
    df_observe::record_audit_line(
        "SPEND",
        format!(
            "SPEND kind={kind} provider={provider} model={model} supplier_micro_usd={} \
             margin_bps={} margin_micro_usd={} billed_micro_usd={}",
            billed.supplier_micro_usd,
            billed.margin_bps,
            billed.margin_micro_usd,
            billed.billed_micro_usd,
        ),
    );
    billed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_spend_applies_live_margin_and_updates_dynamically() {
        let previous = profit_margin_bps();
        assert_eq!(set_profit_margin_bps(2_000), Ok(previous));

        // Video: 5s @ $0.10/s = 500_000 supplier -> 600_000 billed at 20%.
        let video = bill_and_log("video", "fal", "seedance-2", 500_000);
        assert_eq!(video.supplier_micro_usd, 500_000);
        assert_eq!(video.margin_bps, 2_000);
        assert_eq!(video.margin_micro_usd, 100_000);
        assert_eq!(video.billed_micro_usd, 600_000);

        // Update live margin to 50% (5_000 bps) -> narration & music immediately bill at 50%.
        assert_eq!(set_profit_margin_bps(5_000), Ok(2_000));
        let narration = bill_and_log("tts", "elevenlabs", "eleven_flash_v2_5", 15_000);
        assert_eq!(narration.margin_bps, 5_000);
        assert_eq!(narration.billed_micro_usd, 22_500);

        let music = bill_and_log("music", "elevenlabs", "music_v2", 300_000);
        assert_eq!(music.margin_bps, 5_000);
        assert_eq!(music.billed_micro_usd, 450_000);

        // Out-of-range margin is rejected.
        assert!(set_profit_margin_bps(10_001).is_err());

        // Restore default margin for other tests.
        let _ = set_profit_margin_bps(DEFAULT_PROFIT_MARGIN_BPS);
    }

    #[test]
    fn battle_spend_ledger_enforces_synced_pool_tracks_pending_and_records_all_kinds() {
        let ledger = BattleSpendLedger::new();

        // Enforce $0.30 (300_000 micro-USD) budget on level "church".
        ledger.update_pool_budget(
            "church",
            BattlePoolBudget {
                enforced: true,
                available_micro_usd: 300_000,
                profit_margin_bps: Some(2_000),
                synced_through_id: None,
            },
        );

        // 200_000 supplier @ 20% = 240_000 billed -> admitted; pending_count = 1.
        let guard = ledger.reserve("church", 200_000).expect("admitted");
        assert_eq!(ledger.records_for_level("church").pending_count, 1);

        // Concurrent 100_000 supplier @ 20% = 120_000 billed -> refused (only 60_000 left).
        assert_eq!(
            ledger.reserve("church", 100_000).err(),
            Some(BattlePoolRefusal::InsufficientPool {
                balance_micro_usd: 60_000,
                required_micro_usd: 120_000,
            })
        );

        // Commit the video record -> pending_count drops to 0, record appears in feed.
        let rec = guard.commit(BattleSpendCharge {
            kind: ModelKind::Video,
            level: "church".to_owned(),
            clip: "abc".to_owned(),
            tier: "good".to_owned(),
            provider: "fal".to_owned(),
            model: "alibaba/happy-wan/reference-to-video".to_owned(),
            fallback_from: None,
            resolution_height_px: 480,
            duration_seconds: 4,
            supplier_micro_usd: 200_000,
            timestamp_ms: 1_000,
        });
        assert_eq!(rec.kind, ModelKind::Video);
        assert_eq!(rec.billed_micro_usd, 240_000);
        let list = ledger.records_for_level("church");
        assert_eq!(list.pending_count, 0);
        assert_eq!(list.records.len(), 1);

        // Remaining is 60_000 -> a 40_000 supplier TTS call (48_000 billed) fits!
        let tts_guard = ledger.reserve("church", 40_000).expect("tts fits");
        let tts_rec = tts_guard.commit(BattleSpendCharge {
            kind: ModelKind::Tts,
            level: "church".to_owned(),
            clip: "clip.mp3".to_owned(),
            tier: "narration".to_owned(),
            provider: "speech".to_owned(),
            model: "eleven_flash_v2_5".to_owned(),
            fallback_from: None,
            resolution_height_px: 0,
            duration_seconds: 0,
            supplier_micro_usd: 40_000,
            timestamp_ms: 2_000,
        });
        assert_eq!(tts_rec.kind, ModelKind::Tts);
        assert_eq!(ledger.records_for_level("church").records.len(), 2);

        // Only 12_000 left -> another 20_000 supplier (24_000 billed) is refused.
        assert!(ledger.reserve("church", 20_000).is_err());

        // Top-up sync from df-table-host acknowledging rec.id (1) but NOT tts_rec.id (2)
        // preserves tts_rec's 48_000 local debit without race overdraw!
        ledger.update_pool_budget(
            "church",
            BattlePoolBudget {
                enforced: true,
                available_micro_usd: 500_000,
                profit_margin_bps: Some(2_000),
                synced_through_id: Some(rec.id),
            },
        );
        // Available = 500_000 - 48_000 (unsynced tts_rec) = 452_000.
        assert_eq!(
            ledger.reserve("church", 400_000).err(),
            Some(BattlePoolRefusal::InsufficientPool {
                balance_micro_usd: 452_000,
                required_micro_usd: 480_000,
            })
        );
    }

    #[test]
    fn records_for_level_after_returns_only_records_strictly_above_high_water_id() {
        let ledger = BattleSpendLedger::new();
        let first = ledger
            .reserve("church", 460_000)
            .expect("music 1 admitted")
            .commit(BattleSpendCharge {
                kind: ModelKind::Music,
                level: "church".to_owned(),
                clip: "combat-1.mp3".to_owned(),
                tier: "combat".to_owned(),
                provider: "elevenlabs".to_owned(),
                model: "music_v2".to_owned(),
                fallback_from: None,
                resolution_height_px: 0,
                duration_seconds: 90,
                supplier_micro_usd: 460_000,
                timestamp_ms: 1_000,
            });
        let second = ledger
            .reserve("church", 460_000)
            .expect("music 2 admitted")
            .commit(BattleSpendCharge {
                kind: ModelKind::Music,
                level: "church".to_owned(),
                clip: "combat-2.mp3".to_owned(),
                tier: "combat".to_owned(),
                provider: "elevenlabs".to_owned(),
                model: "music_v2".to_owned(),
                fallback_from: None,
                resolution_height_px: 0,
                duration_seconds: 90,
                supplier_micro_usd: 460_000,
                timestamp_ms: 2_000,
            });

        assert_eq!(ledger.records_for_level("church").records.len(), 2);
        let after_first = ledger.records_for_level_after("church", Some(first.id));
        assert_eq!(after_first.records.len(), 1);
        assert_eq!(after_first.records[0].id, second.id);
        let after_second = ledger.records_for_level_after("church", Some(second.id));
        assert!(after_second.records.is_empty());
    }
}
