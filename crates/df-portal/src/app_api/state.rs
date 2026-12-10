//! What every handler shares: the account service, the configured origin and the ports.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use df_commerce::margin::{DEFAULT_PROFIT_MARGIN_BPS, MarginError, validate_margin_bps};
use df_customer::{AccountStore, Authenticated, CustomerService, EmailSender, ServiceError};

use super::table_origin::TableOrigin;
use super::{guard::GuardState, ports::Ports};
use crate::PortalOrigin;

pub struct AppApiState<S, M, P> {
    pub(super) service: CustomerService<S, M>,
    pub(super) origin: Arc<PortalOrigin>,
    pub(super) ports: Arc<P>,
    pub(super) table_origin: Arc<TableOrigin>,
    pub(super) table_tasks: Arc<TableTasks>,
    pub(super) profit_margin_bps: Arc<AtomicU32>,
    /// Development-only prefilled sign-in accounts advertised to `df-account-app`. Always empty
    /// outside `Profile::Development`.
    pub(super) dev_sign_in: Arc<Vec<df_account_app::wire::DevSignIn>>,
    /// Development-only local email outbox, enabling `POST /app/api/dev/verify-link`. Always
    /// `None` outside `Profile::Development`.
    pub(super) dev_outbox: Option<Arc<df_customer::DevOutbox>>,
}

/// The most table actions in flight at once; another is refused as busy.
const MAXIMUM_TABLE_ACTIONS: usize = 256;
/// The most projections (the QR code and the serialization of a reply) running at once.
const MAXIMUM_PROJECTIONS: usize = 1_024;
/// How long shutdown waits for cancelled work to be joined.
const CANCELLED_JOIN_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Work a request dispatches, owned by a tracked task.
pub type DispatchedWork = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Carries one request's diagnostic context (its trace) into the work the request dispatches to
/// an owned task, which outlives the request's own future. The composition that traces requests
/// puts one in each request's extensions; the table action runs inside it, so what the action
/// records carries the request's trace.
#[derive(Clone)]
pub struct DispatchScope(std::sync::Arc<dyn Fn(DispatchedWork) -> DispatchedWork + Send + Sync>);

impl DispatchScope {
    /// A scope that runs dispatched work through `wrap`.
    pub fn new(wrap: impl Fn(DispatchedWork) -> DispatchedWork + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(wrap))
    }

    pub(super) fn wrap(&self, work: DispatchedWork) -> DispatchedWork {
        (self.0)(work)
    }
}

/// The work the portal runs on behalf of a table request: actions, and the blocking projection of
/// a reply. Each is owned here, not by the request that asked for it, so a disconnect cannot
/// leave one running unrecorded; they end on their own limit, and `shutdown` ends and joins what
/// is left.
#[derive(Default)]
pub struct TableTasks {
    running: std::sync::Mutex<Running>,
}

#[derive(Default)]
struct Running {
    set: tokio::task::JoinSet<()>,
    is_closed: bool,
}

impl TableTasks {
    /// Admits one task under `limit` running ones, or refuses it: `Busy` over the limit,
    /// `Unavailable` once shut down.
    fn admit(
        &self,
        limit: usize,
        start: impl FnOnce(&mut tokio::task::JoinSet<()>),
    ) -> Result<(), super::guard::ApiFailure> {
        let mut running = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if running.is_closed {
            return Err(super::guard::ApiFailure::of(
                df_account_app::wire::ErrorCode::Unavailable,
            ));
        }
        while running.set.try_join_next().is_some() {}
        if running.set.len() >= limit {
            return Err(super::guard::ApiFailure::of(
                df_account_app::wire::ErrorCode::Busy,
            ));
        }
        start(&mut running.set);
        Ok(())
    }

    /// Runs `work` as an owned task, or refuses (`Busy`) when too many are running.
    pub(super) fn spawn(
        &self,
        work: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Result<(), super::guard::ApiFailure> {
        self.admit(MAXIMUM_TABLE_ACTIONS, |set| {
            set.spawn(work);
        })
    }

    /// Runs blocking `work` as an owned task, or refuses it as `spawn` does.
    pub(super) fn spawn_blocking(
        &self,
        work: impl FnOnce() + Send + 'static,
    ) -> Result<(), super::guard::ApiFailure> {
        self.admit(MAXIMUM_PROJECTIONS, |set| {
            set.spawn_blocking(work);
        })
    }

    /// Ends the work at shutdown: no new task is admitted, running ones get `grace` to finish
    /// (none with a zero `grace`), and what is left is cancelled (an action records that it was
    /// abandoned, whether or not it had started) and joined for at most `CANCELLED_JOIN_LIMIT`.
    /// A projection already running on a blocking thread cannot be cancelled; one that outlasts
    /// that join is let go when the set is dropped. It is a QR code and a serialization, and
    /// records nothing.
    pub async fn shutdown(&self, grace: std::time::Duration) {
        let mut set = {
            let mut running = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            running.is_closed = true;
            std::mem::take(&mut running.set)
        };
        let is_ended = !grace.is_zero()
            && tokio::time::timeout(grace, async { while set.join_next().await.is_some() {} })
                .await
                .is_ok();
        if !is_ended {
            set.abort_all();
            let _ = tokio::time::timeout(CANCELLED_JOIN_LIMIT, async {
                while set.join_next().await.is_some() {}
            })
            .await;
        }
    }

    /// How many are running (tasks that have ended are reaped first).
    #[cfg(test)]
    pub(super) fn running(&self) -> usize {
        let mut running = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while running.set.try_join_next().is_some() {}
        running.set.len()
    }
}

impl<S, M, P> Clone for AppApiState<S, M, P> {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            origin: Arc::clone(&self.origin),
            ports: Arc::clone(&self.ports),
            table_origin: Arc::clone(&self.table_origin),
            table_tasks: Arc::clone(&self.table_tasks),
            profit_margin_bps: Arc::clone(&self.profit_margin_bps),
            dev_sign_in: Arc::clone(&self.dev_sign_in),
            dev_outbox: self.dev_outbox.as_ref().map(Arc::clone),
        }
    }
}

/// Environment variable overriding the initial portal profit margin in basis points (`0..=10_000`).
pub const PROFIT_MARGIN_BPS_VARIABLE: &str = "DF_PROFIT_MARGIN_BPS";

fn initial_profit_margin_bps_from(raw: Option<&str>) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .and_then(|bps| validate_margin_bps(bps).ok())
        .unwrap_or(DEFAULT_PROFIT_MARGIN_BPS)
}

impl<S, M, P> AppApiState<S, M, P> {
    pub fn new(service: CustomerService<S, M>, origin: PortalOrigin, ports: Arc<P>) -> Self {
        let env_raw = std::env::var(PROFIT_MARGIN_BPS_VARIABLE).ok();
        let initial_margin = initial_profit_margin_bps_from(env_raw.as_deref());
        Self {
            service,
            origin: Arc::new(origin),
            ports,
            table_origin: Arc::new(TableOrigin::none()),
            table_tasks: Arc::new(TableTasks::default()),
            profit_margin_bps: Arc::new(AtomicU32::new(initial_margin)),
            dev_sign_in: Arc::new(Vec::new()),
            dev_outbox: None,
        }
    }

    /// Configures the initial profit margin in basis points (`0..=10_000`) at startup.
    pub fn with_profit_margin_bps(self, margin_bps: u32) -> Result<Self, MarginError> {
        let validated = validate_margin_bps(margin_bps)?;
        self.profit_margin_bps.store(validated, Ordering::Relaxed);
        Ok(self)
    }

    /// Current configured profit margin in basis points (default `2_000` = 20.00%).
    pub fn profit_margin_bps(&self) -> u32 {
        self.profit_margin_bps.load(Ordering::Relaxed)
    }

    /// Dynamically updates the configured profit margin in basis points (`0..=10_000`),
    /// returning the previous value.
    pub fn set_profit_margin_bps(&self, margin_bps: u32) -> Result<u32, MarginError> {
        let validated = validate_margin_bps(margin_bps)?;
        Ok(self.profit_margin_bps.swap(validated, Ordering::Relaxed))
    }

    /// The table work this state runs, for the composition to end at shutdown
    /// (`TableTasks::shutdown`).
    pub fn table_tasks(&self) -> Arc<TableTasks> {
        Arc::clone(&self.table_tasks)
    }

    /// Where this deployment's tables live; until it is set no table link validates, so no table
    /// is ever shown ready.
    pub fn with_table_origin(mut self, table_origin: TableOrigin) -> Self {
        self.table_origin = Arc::new(table_origin);
        self
    }

    /// Attaches development-only quick sign-in accounts and optional local mail outbox lookup.
    /// Callers must never invoke this in `Demo` or `Production` profiles.
    pub fn with_dev_auth(
        mut self,
        accounts: Vec<df_account_app::wire::DevSignIn>,
        outbox: Option<Arc<df_customer::DevOutbox>>,
    ) -> Self {
        self.dev_sign_in = Arc::new(accounts);
        self.dev_outbox = outbox;
        self
    }
}

impl<S: AccountStore, M: EmailSender, P: Ports> GuardState for AppApiState<S, M, P> {
    fn origin(&self) -> &str {
        self.origin.as_str()
    }

    async fn authenticate(
        &self,
        session_token: &str,
    ) -> Result<Option<Authenticated>, ServiceError> {
        self.service.authenticate(session_token).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_profit_margin_parses_valid_env_and_falls_back_on_invalid() {
        assert_eq!(
            initial_profit_margin_bps_from(None),
            DEFAULT_PROFIT_MARGIN_BPS
        );
        assert_eq!(initial_profit_margin_bps_from(Some("0")), 0);
        assert_eq!(initial_profit_margin_bps_from(Some(" 3500 ")), 3_500);
        assert_eq!(initial_profit_margin_bps_from(Some("10000")), 10_000);
        assert_eq!(
            initial_profit_margin_bps_from(Some("10001")),
            DEFAULT_PROFIT_MARGIN_BPS
        );
        assert_eq!(
            initial_profit_margin_bps_from(Some("not-a-number")),
            DEFAULT_PROFIT_MARGIN_BPS
        );
    }
}
