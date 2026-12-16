//! Run pacing clock, roll serial generation, and shared scene/error helpers for check flows.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use df_playground::scene::SceneChange;
use df_rules::roll::RollStyle;

use super::super::request::{CheckError, CheckRouteError};
use crate::persona::request::PersonaError;
use crate::state::AppState;

/// Gives each roll of the host its own id on the card.
static NEXT_ROLL: AtomicU64 = AtomicU64::new(0);

pub(super) fn next_roll_serial() -> u64 {
    NEXT_ROLL.fetch_add(1, Ordering::Relaxed)
}

/// The clock of a run: the milliseconds since it began, and a wait until a later one.
pub(in crate::persona::check) trait Pacer: Sync {
    fn elapsed_ms(&self) -> u64;

    /// Waits until `offset_ms` after the run began; returns at once when that has passed.
    fn sleep_until_ms(&self, offset_ms: u64) -> impl Future<Output = ()> + Send;
}

/// The clock a run has in the host: tokio's, from the moment it began.
pub(in crate::persona::check) struct RunClock {
    began: tokio::time::Instant,
}

impl RunClock {
    pub(in crate::persona::check) fn start() -> Self {
        Self {
            began: tokio::time::Instant::now(),
        }
    }
}

impl Pacer for RunClock {
    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_until_ms(&self, offset_ms: u64) -> impl Future<Output = ()> + Send {
        tokio::time::sleep_until(self.began + Duration::from_millis(offset_ms))
    }
}

pub(super) fn failed(cause: impl Into<CheckError>) -> CheckRouteError {
    CheckRouteError::BadRequest {
        cause: cause.into(),
    }
}

pub(super) async fn apply(app: &AppState, change: SceneChange) -> Result<u64, CheckRouteError> {
    crate::playground::apply_scene_changes(app, vec![change])
        .await
        .map(|applied| applied.revision)
        .map_err(|error| failed(PersonaError::from(error)))
}

/// The part of `style` a damage roll takes: Great Weapon Fighting's floor, never Archery's bonus.
pub(super) fn damage_part(style: RollStyle) -> RollStyle {
    RollStyle {
        archery: false,
        ..style
    }
}
