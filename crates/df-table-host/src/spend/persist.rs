//! Coalescing background persistence queue and fail-closed disk load/save for `session-pool.json`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use df_commerce::margin::{DEFAULT_PROFIT_MARGIN_BPS, validate_margin_bps};

use super::types::{
    MAX_APPLIED_CONTRIBUTION_OPS, MAX_SESSION_POOL_MICRO_USD, SESSION_POOL_FILE_NAME,
    SessionPoolSnapshot, is_production_runtime, now_unix_ms,
};
use crate::atomic_file::write_atomically;

pub(super) struct PersistSlot {
    pending: Option<(u64, SessionPoolSnapshot)>,
    latest_revision: u64,
    pub(super) writer_active: bool,
}

/// Serialized, coalescing background persistence queue for `session-pool.json`.
///
/// Guarantees that `serde_json` serialization and `write_atomically` (`fsync`) never run while
/// `SessionSpendLedger::state` is locked, never block a Tokio worker thread, and never allow an
/// older snapshot revision to overwrite a newer revision on disk.
pub(super) struct PersistQueue {
    pub(super) path: PathBuf,
    pub(super) slot: Mutex<PersistSlot>,
    /// Serializes disk writes and records the highest revision attempted/written.
    pub(super) io_lock: Mutex<u64>,
    pub(super) last_error: Mutex<Option<String>>,
}

impl PersistQueue {
    pub(super) fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            slot: Mutex::new(PersistSlot {
                pending: None,
                latest_revision: 0,
                writer_active: false,
            }),
            io_lock: Mutex::new(0),
            last_error: Mutex::new(None),
        })
    }

    pub(super) fn write_snapshot(&self, revision: u64, snapshot: &SessionPoolSnapshot) {
        let mut last_written = self.io_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if revision <= *last_written {
            return;
        }
        match save_pool(&self.path, snapshot) {
            Ok(()) => {
                *last_written = revision;
                *self
                    .last_error
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
            }
            Err(error) => {
                *last_written = revision;
                *self
                    .last_error
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(error.to_string());
            }
        }
    }

    pub(super) fn schedule(self: &Arc<Self>, revision: u64, snapshot: SessionPoolSnapshot) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let spawn_writer = {
                let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
                if revision <= slot.latest_revision {
                    return;
                }
                slot.latest_revision = revision;
                slot.pending = Some((revision, snapshot));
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
            // Outside a Tokio runtime (synchronous tests/CLI), write synchronously after the
            // state mutex has already been released.
            self.write_snapshot(revision, &snapshot);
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

fn fail_closed_snapshot() -> SessionPoolSnapshot {
    SessionPoolSnapshot {
        enforced: true,
        pool_balance_micro_usd: 0,
        ..SessionPoolSnapshot::default()
    }
}

fn backup_corrupt_pool(path: &Path) -> Option<PathBuf> {
    let ts = now_unix_ms();
    let mut backup = path.as_os_str().to_os_string();
    backup.push(format!(".corrupt.{ts}"));
    let backup_path = PathBuf::from(backup);
    std::fs::rename(path, &backup_path).ok()?;
    Some(backup_path)
}

pub(super) fn load_pool(path: &Path) -> SessionPoolSnapshot {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SessionPoolSnapshot::default();
        }
        Err(_error) => {
            return fail_closed_snapshot();
        }
    };
    match serde_json::from_slice::<SessionPoolSnapshot>(&bytes) {
        Ok(mut snapshot) => {
            let over_cap = snapshot.pool_balance_micro_usd > MAX_SESSION_POOL_MICRO_USD
                || snapshot
                    .account_balances
                    .values()
                    .any(|&balance| balance > MAX_SESSION_POOL_MICRO_USD);
            if over_cap {
                let _backup = backup_corrupt_pool(path);
                return fail_closed_snapshot();
            }
            if validate_margin_bps(snapshot.profit_margin_bps).is_err() {
                snapshot.profit_margin_bps = DEFAULT_PROFIT_MARGIN_BPS;
            }
            if is_production_runtime() {
                snapshot.enforced = true;
            }
            while snapshot.applied_contribution_ops.len() > MAX_APPLIED_CONTRIBUTION_OPS {
                snapshot.applied_contribution_ops.pop_front();
            }
            snapshot
        }
        Err(_error) => {
            let _backup = backup_corrupt_pool(path);
            fail_closed_snapshot()
        }
    }
}

fn save_pool(path: &Path, snapshot: &SessionPoolSnapshot) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(SESSION_POOL_FILE_NAME);
    let bytes = serde_json::to_vec_pretty(snapshot)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomically(parent, file_name, &bytes)
}
