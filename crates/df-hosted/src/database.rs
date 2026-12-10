//! Connection drivers remain owned; migrations are serialized and recorded transactionally.

use std::{
    future::Future,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::{Mutex, MutexGuard},
    task::JoinHandle,
};
use tokio_postgres::{Client, Config};

use df_persistence::postgres_tls::{PostgresTransport, connect};

/// Default bounded connection pool size for hosted database adapters.
pub(crate) const DEFAULT_POOL_SIZE: usize = 3;

/// Bounded connection pool size for `TablePlacementDirectory` and `Finance`.
pub(crate) const SECONDARY_POOL_SIZE: usize = 2;

pub(crate) struct Connection {
    pub(crate) client: Client,
    pub(crate) driver: Driver,
}

pub(crate) struct Driver(JoinHandle<()>);

impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Connection {
    pub(crate) async fn open(
        config: &Config,
        transport: &PostgresTransport,
    ) -> Result<Self, DatabaseError> {
        let (client, connection) =
            tokio::time::timeout(Duration::from_secs(5), connect(config, transport))
                .await
                .map_err(|_| DatabaseError::Connect)?
                .map_err(|_| DatabaseError::Connect)?;
        let driver = tokio::spawn(async move {
            if connection.await.is_err() {
                df_observe::record_audit_line(
                    "hosted.database_connection_ended",
                    "HOSTED database_connection_ended".to_owned(),
                );
            }
        });
        let owned = Self {
            client,
            driver: Driver(driver),
        };
        owned
            .client
            .batch_execute(
                "SET statement_timeout = '5s'; SET lock_timeout = '5s'; \
             SET idle_in_transaction_session_timeout = '10s'",
            )
            .await
            .map_err(DatabaseError::Query)?;
        Ok(owned)
    }

    pub(crate) async fn open_with_role(
        config: &Config,
        transport: &PostgresTransport,
        role: Option<&str>,
    ) -> Result<Self, DatabaseError> {
        let connection = Self::open(config, transport).await?;
        if let Some(role) = role {
            connection
                .client
                .batch_execute(&format!("SET ROLE {role}"))
                .await
                .map_err(DatabaseError::Query)?;
        }
        Ok(connection)
    }
}

struct LazySlot<T> {
    inner: Mutex<Option<T>>,
    open: AtomicBool,
}

/// Bounded round-robin slot pool with lazy opening, preference for already-open idle slots,
/// automatic reconnect when a slot's handle closes, and fallback to waiting on an already-open
/// slot when dialing a new connection fails (e.g. under a tight PostgreSQL `CONNECTION LIMIT`).
pub(crate) struct LazySlots<T> {
    slots: Vec<LazySlot<T>>,
    next: AtomicUsize,
}

impl<T> LazySlots<T> {
    pub(crate) fn new(first: T, size: usize) -> Self {
        let size = size.max(1);
        let mut slots = Vec::with_capacity(size);
        slots.push(LazySlot {
            inner: Mutex::new(Some(first)),
            open: AtomicBool::new(true),
        });
        for _ in 1..size {
            slots.push(LazySlot {
                inner: Mutex::new(None),
                open: AtomicBool::new(false),
            });
        }
        Self {
            slots,
            next: AtomicUsize::new(0),
        }
    }

    async fn lock_first(&self) -> MutexGuard<'_, Option<T>> {
        self.slots[0].inner.lock().await
    }

    fn first_open_slot_from(&self, start: usize) -> Option<usize> {
        let len = self.slots.len();
        (0..len)
            .map(|offset| (start + offset) % len)
            .find(|&idx| self.slots[idx].open.load(Ordering::Acquire))
    }

    async fn wait_for_open_slot(
        &self,
        start: usize,
        failed_index: usize,
        is_live: &impl Fn(&T) -> bool,
    ) -> Option<MutexGuard<'_, Option<T>>> {
        let len = self.slots.len();
        // First check if any open slot became free while the dial was in flight.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.slots[idx].inner.try_lock()
                && guard.as_ref().is_some_and(is_live)
            {
                self.slots[idx].open.store(true, Ordering::Release);
                return Some(guard);
            }
        }
        // Otherwise wait on another slot known to hold an open connection.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if idx == failed_index || !self.slots[idx].open.load(Ordering::Acquire) {
                continue;
            }
            let guard = self.slots[idx].inner.lock().await;
            if guard.as_ref().is_some_and(is_live) {
                return Some(guard);
            }
            self.slots[idx].open.store(false, Ordering::Release);
        }
        None
    }

    pub(crate) async fn acquire<E, F, Fut>(
        &self,
        is_live: impl Fn(&T) -> bool,
        dial: F,
    ) -> Result<MutexGuard<'_, Option<T>>, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let len = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % len;
        // Pass 1: prefer an already-open, non-closed idle slot before dialing an un-opened slot.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.slots[idx].inner.try_lock() {
                if guard.as_ref().is_some_and(&is_live) {
                    self.slots[idx].open.store(true, Ordering::Release);
                    return Ok(guard);
                }
                self.slots[idx].open.store(false, Ordering::Release);
            }
        }
        // Pass 2: claim any unlocked slot to dial/reconnect, or await an open slot if all busy.
        let (slot_index, mut guard) = {
            let mut chosen = None;
            for offset in 0..len {
                let idx = (start + offset) % len;
                if let Ok(guard) = self.slots[idx].inner.try_lock() {
                    chosen = Some((idx, guard));
                    break;
                }
            }
            match chosen {
                Some(found) => found,
                None => {
                    let wait_idx = self.first_open_slot_from(start).unwrap_or(start);
                    (wait_idx, self.slots[wait_idx].inner.lock().await)
                }
            }
        };
        if guard.as_ref().is_some_and(&is_live) {
            self.slots[slot_index].open.store(true, Ordering::Release);
            return Ok(guard);
        }
        *guard = None;
        self.slots[slot_index].open.store(false, Ordering::Release);
        match dial().await {
            Ok(fresh) => {
                *guard = Some(fresh);
                self.slots[slot_index].open.store(true, Ordering::Release);
                Ok(guard)
            }
            Err(err) => {
                drop(guard);
                if let Some(fallback) = self.wait_for_open_slot(start, slot_index, &is_live).await {
                    return Ok(fallback);
                }
                Err(err)
            }
        }
    }
}

enum PoolOrigin {
    Single,
    Dial {
        config: Box<Config>,
        transport: PostgresTransport,
        role: Option<String>,
    },
}

struct PoolInner {
    slots: LazySlots<Connection>,
    origin: PoolOrigin,
}

/// Bounded PostgreSQL connection pool modeled on `df-persistence`'s `AccountStore` pool: fixed
/// round-robin slots with lazy opening, automatic reconnect on closed clients, and per-slot
/// mutex checkout so transaction-scoped advisory locks and row locks stay bound to one session.
#[derive(Clone)]
pub(crate) struct Pool(Arc<PoolInner>);

/// Checked-out connection from a [`Pool`]; returns the slot to the pool on drop.
pub(crate) struct PoolGuard<'a> {
    slot: MutexGuard<'a, Option<Connection>>,
}

impl Deref for PoolGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.slot
            .as_ref()
            .expect("pool guard always holds a live connection")
    }
}

impl DerefMut for PoolGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.slot
            .as_mut()
            .expect("pool guard always holds a live connection")
    }
}

impl From<Connection> for Pool {
    fn from(connection: Connection) -> Self {
        Self::single(connection)
    }
}

impl Pool {
    /// Wraps a single already-opened connection (used in tests that run `SET ROLE` before passing
    /// the connection to an adapter).
    pub(crate) fn single(connection: Connection) -> Self {
        Self(Arc::new(PoolInner {
            slots: LazySlots::new(connection, 1),
            origin: PoolOrigin::Single,
        }))
    }

    /// Opens a bounded pool of `size` connections (eagerly opening slot 0 to fail fast on
    /// unreachable or misconfigured databases; additional slots open lazily on demand).
    pub(crate) async fn open(
        config: Config,
        transport: PostgresTransport,
        size: usize,
    ) -> Result<Self, DatabaseError> {
        Self::open_with_role(config, transport, size, None).await
    }

    /// Opens a bounded pool where every newly dialed connection executes `SET ROLE <role>`.
    /// Caller must validate `role` as an ASCII lowercase identifier before calling.
    pub(crate) async fn open_with_role(
        config: Config,
        transport: PostgresTransport,
        size: usize,
        role: Option<&str>,
    ) -> Result<Self, DatabaseError> {
        let first = Connection::open_with_role(&config, &transport, role).await?;
        Ok(Self(Arc::new(PoolInner {
            slots: LazySlots::new(first, size),
            origin: PoolOrigin::Dial {
                config: Box::new(config),
                transport,
                role: role.map(str::to_owned),
            },
        })))
    }

    /// Checks out a connection slot, preferring already-open idle slots and falling back to an
    /// open slot if dialing an additional slot fails.
    pub(crate) async fn acquire(&self) -> Result<PoolGuard<'_>, DatabaseError> {
        match &self.0.origin {
            PoolOrigin::Single => {
                let slot = self.0.slots.lock_first().await;
                if slot.is_none() {
                    return Err(DatabaseError::Connect);
                }
                Ok(PoolGuard { slot })
            }
            PoolOrigin::Dial {
                config,
                transport,
                role,
            } => {
                let slot = self
                    .0
                    .slots
                    .acquire(
                        |conn| !conn.client.is_closed(),
                        || Connection::open_with_role(config, transport, role.as_deref()),
                    )
                    .await?;
                Ok(PoolGuard { slot })
            }
        }
    }
}

#[derive(Debug)]
pub(crate) enum DatabaseError {
    Connect,
    Query(tokio_postgres::Error),
    Migration {
        number: i32,
        cause: tokio_postgres::Error,
    },
}

#[derive(Clone)]
pub(crate) struct Connector {
    pub(crate) config: Config,
    pub(crate) transport: PostgresTransport,
}

impl crate::campaign_store::Connect for Connector {
    fn connect(&self) -> crate::campaign_store::ConnectFuture<'_> {
        Box::pin(async move {
            let (client, connection) = tokio::time::timeout(
                Duration::from_secs(5),
                connect(&self.config, &self.transport),
            )
            .await
            .map_err(|_| df_campaign::errors::StoreError::Unavailable)?
            .map_err(|_| df_campaign::errors::StoreError::Unavailable)?;
            let driver = tokio::spawn(async move {
                if connection.await.is_err() {
                    df_observe::record_audit_line(
                        "hosted.campaign_connection_ended",
                        "HOSTED campaign_connection_ended".to_owned(),
                    );
                }
            });
            Ok((client, driver))
        })
    }
}

/// This process serializes its startup; the database lock also protects concurrent instances.
static MIGRATION_LOCK: Mutex<()> = Mutex::const_new(());

/// Test builds only (`#[cfg(test)]`; production startup calls `migrate_with_prices` with the
/// configured catalog): applies the hosted migrations and publishes the customer prices read from
/// `finance::DEFAULT_CUSTOMER_PRICES`, a path relative to the working directory.
#[cfg(test)]
pub(crate) async fn migrate(connection: &mut Connection) -> Result<(), DatabaseError> {
    migrate_with_prices(connection, approved_test_catalog()).await
}

/// Test builds only: an approved copy of the repository customer price file. The tests exercise
/// purchases and funding, which need an approved price version, and the repository catalog is not
/// approved yet. Written once per process, so concurrent tests never read a half-written file.
#[cfg(test)]
pub(crate) fn approved_test_catalog() -> &'static std::path::Path {
    static APPROVED: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    APPROVED.get_or_init(|| {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(crate::finance::DEFAULT_CUSTOMER_PRICES);
        let approved = std::fs::read_to_string(&source)
            .expect("the repository customer price file")
            .replacen("\"approved\": false", "\"approved\": true", 1);
        let path = std::env::temp_dir().join(format!(
            "df-hosted-approved-prices-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, approved).expect("the approved test catalog");
        path
    })
}

/// Applies the hosted migrations, then publishes the customer prices read from `prices` (found by
/// configuration, `Config::customer_prices`). Any price failure is audited and returned as
/// `DatabaseError::Connect`; production startup and the tests' fixtures call this.
pub(crate) async fn migrate_with_prices(
    connection: &mut Connection,
    prices: &std::path::Path,
) -> Result<(), DatabaseError> {
    apply(connection, MIGRATIONS).await?;
    crate::finance::publish_customer_prices(&mut connection.client, prices)
        .await
        .map_err(|_| {
            df_observe::record_audit_line(
                "hosted.customer_prices_failed",
                "SPEND customer_prices_failed".to_owned(),
            );
            DatabaseError::Connect
        })
}

pub(crate) async fn apply(
    connection: &mut Connection,
    migrations: &[(i32, &str)],
) -> Result<(), DatabaseError> {
    let _local = MIGRATION_LOCK.lock().await;
    let transaction = connection
        .client
        .transaction()
        .await
        .map_err(DatabaseError::Query)?;
    transaction
        .batch_execute(
            "SELECT pg_advisory_xact_lock(7000021); \
             CREATE SCHEMA IF NOT EXISTS hosted; \
             CREATE TABLE IF NOT EXISTS hosted.migration \
             (number integer PRIMARY KEY, \
              applied_at timestamptz NOT NULL DEFAULT clock_timestamp())",
        )
        .await
        .map_err(DatabaseError::Query)?;
    let mut media_catalog_migrated = false;
    let mut imagery_migrated = false;
    for (number, sql) in migrations {
        if (10..=14).contains(number) {
            if !media_catalog_migrated {
                df_persistence::media_catalog::migrate_in(&transaction)
                    .await
                    .map_err(|cause| DatabaseError::Migration {
                        number: *number,
                        cause,
                    })?;
                media_catalog_migrated = true;
            }
            continue;
        }
        if (38..=53).contains(number) || *number == 55 {
            if !imagery_migrated {
                df_persistence::imagery_migrations::migrate_in(&transaction)
                    .await
                    .map_err(|cause| DatabaseError::Migration {
                        number: *number,
                        cause,
                    })?;
                imagery_migrated = true;
            }
            continue;
        }
        if transaction
            .query_opt(
                "SELECT number FROM hosted.migration WHERE number = $1",
                &[number],
            )
            .await
            .map_err(DatabaseError::Query)?
            .is_some()
        {
            continue;
        }
        // AccountStore owns its migration ledger; applying accounts here would create two ledgers.
        let payload = if *number == 1 {
            sql.strip_prefix(concat!(
                "-- UNAPPLIED SOURCE DRAFT: consumer contracts, limits, driver and scope binding ",
                "pending.\n-- No runtime policy grants access until the approved database scope ",
                "resolver exists.\nBEGIN;\n",
            ))
            .and_then(|body| body.trim_end().strip_suffix("COMMIT;"))
            .ok_or(DatabaseError::Connect)?
        } else {
            sql
        };
        transaction
            .batch_execute(payload)
            .await
            .map_err(|cause| DatabaseError::Migration {
                number: *number,
                cause,
            })?;
        transaction
            .execute(
                "INSERT INTO hosted.migration(number) VALUES ($1)",
                &[number],
            )
            .await
            .map_err(DatabaseError::Query)?;
    }
    transaction.commit().await.map_err(DatabaseError::Query)
}

/// Ordered hosted migration list of `(number, sql)`. `apply` runs these in order. Numbers 10 to 14
/// are delegated to the media catalog installer and 38 to 53 plus 55 to the imagery installer, each
/// with its own ledger; every other number is recorded in `hosted.migration`.
pub(crate) const MIGRATIONS: &[(i32, &str)] = &[
    (
        1,
        include_str!("../../df-persistence/migrations/0001_game_decisions.sql"),
    ),
    (
        3,
        include_str!("../../df-persistence/migrations/0003_story_memory.sql"),
    ),
    (
        8,
        include_str!("../../df-persistence/migrations/0008_campaigns.sql"),
    ),
    (
        9,
        include_str!("../../df-persistence/migrations/0009_lobby.sql"),
    ),
    (
        10,
        include_str!("../../df-persistence/migrations/0010_media_catalog.sql"),
    ),
    (
        11,
        include_str!("../../df-persistence/migrations/0011_character_library.sql"),
    ),
    (
        12,
        include_str!("../../df-persistence/migrations/0012_media_exports.sql"),
    ),
    (
        13,
        include_str!("../../df-persistence/migrations/0013_recovery_journal.sql"),
    ),
    (
        14,
        include_str!("../../df-persistence/migrations/0014_media_sweep.sql"),
    ),
    (
        15,
        include_str!("../../df-persistence/migrations/0015_runtime_directory.sql"),
    ),
    (
        16,
        include_str!("../../df-persistence/migrations/0016_table_sessions.sql"),
    ),
    (
        18,
        include_str!("../../df-persistence/migrations/0018_runtime_roles.sql"),
    ),
    (
        20,
        include_str!("../../df-persistence/migrations/0020_finance_journal.sql"),
    ),
    (
        21,
        include_str!("../../df-persistence/migrations/0021_finance_funding.sql"),
    ),
    (
        22,
        include_str!("../../df-persistence/migrations/0022_finance_admission.sql"),
    ),
    (
        23,
        include_str!("../../df-persistence/migrations/0023_finance_refunds_disputes.sql"),
    ),
    (
        24,
        include_str!("../../df-persistence/migrations/0024_finance_boundary.sql"),
    ),
    (
        25,
        include_str!("../../df-persistence/migrations/0025_finance_refunds_disputes_boundary.sql"),
    ),
    (
        31,
        include_str!("../../df-persistence/migrations/0031_host_funding.sql"),
    ),
    (
        36,
        include_str!("../../df-persistence/migrations/0036_campaign_settings.sql"),
    ),
    (
        37,
        include_str!(
            "../../df-persistence/migrations/0037_campaign_preferences_owner_boundary.sql"
        ),
    ),
    (
        38,
        include_str!("../../df-persistence/migrations/0038_imagery_operations.sql"),
    ),
    (100, include_str!("../migrations/0100_stripe_checkout.sql")),
    (101, include_str!("../migrations/0101_paypal_checkout.sql")),
    (
        102,
        include_str!("../migrations/0102_trial_claim_grant.sql"),
    ),
    (
        103,
        include_str!("../migrations/0103_stripe_payment_intent.sql"),
    ),
    (
        104,
        include_str!("../migrations/0104_ledger_environment_and_reversals.sql"),
    ),
    (105, include_str!("../migrations/0105_stripe_on_hold.sql")),
    (
        107,
        include_str!("../migrations/0107_checkout_settlement.sql"),
    ),
    (
        109,
        include_str!("../migrations/0109_checkout_recovery_and_fence.sql"),
    ),
    (
        108,
        include_str!("../migrations/0108_trial_claim_in_trigger.sql"),
    ),
    (
        110,
        include_str!("../migrations/0110_trial_claim_only_through_trigger.sql"),
    ),
    (
        111,
        include_str!("../migrations/0111_fact_provider_times.sql"),
    ),
    (112, include_str!("../migrations/0112_dispute_replaced.sql")),
    (113, include_str!("../migrations/0113_account_records.sql")),
    (
        114,
        include_str!("../migrations/0114_account_records_round4.sql"),
    ),
    (
        115,
        include_str!("../migrations/0115_checkout_on_hold_status.sql"),
    ),
    (
        58,
        include_str!("../../df-persistence/migrations/0058_portal_runtime_media_read.sql"),
    ),
    (
        59,
        include_str!("../../df-persistence/migrations/0059_host_lobby_cancel_to_finance.sql"),
    ),
    (
        61,
        include_str!("../../df-persistence/migrations/0061_host_table_checks.sql"),
    ),
    (
        62,
        include_str!("../../df-persistence/migrations/0062_host_lock_order_and_table_state.sql"),
    ),
    (
        66,
        include_str!("../../df-persistence/migrations/0066_host_funding_context_pinned.sql"),
    ),
    (
        69,
        include_str!(
            "../../df-persistence/migrations/0069_campaign_operation_replacement_namespaces.sql"
        ),
    ),
    (
        70,
        include_str!("../../df-persistence/migrations/0070_campaign_session_past_lobby.sql"),
    ),
    (
        74,
        include_str!("../../df-persistence/migrations/0074_campaigns_mature.sql"),
    ),
    (
        64,
        include_str!("../../df-persistence/migrations/0064_hosted_authority_demo_guard.sql"),
    ),
    (
        65,
        include_str!("../../df-persistence/migrations/0065_external_refund_event.sql"),
    ),
    (
        71,
        include_str!("../../df-persistence/migrations/0071_dispute_correction_event.sql"),
    ),
    (
        77,
        include_str!("../../df-persistence/migrations/0077_held_back_credit.sql"),
    ),
    (
        78,
        include_str!("../../df-persistence/migrations/0078_allocation_membership.sql"),
    ),
    (
        79,
        include_str!("../../df-persistence/migrations/0079_portal_runtime_account_reads.sql"),
    ),
    (
        81,
        include_str!("../../df-persistence/migrations/0081_session_pace.sql"),
    ),
    (
        82,
        include_str!("../../df-persistence/migrations/0082_campaign_settings_operation.sql"),
    ),
    (
        83,
        include_str!("../../df-persistence/migrations/0083_portal_runtime_session_lifecycle.sql"),
    ),
    (
        80,
        include_str!("../../df-persistence/migrations/0080_held_back_balance.sql"),
    ),
    (
        84,
        include_str!("../../df-persistence/migrations/0084_table_placement.sql"),
    ),
    (
        85,
        include_str!("../../df-persistence/migrations/0085_held_back_reviews.sql"),
    ),
    (
        86,
        include_str!("../../df-persistence/migrations/0086_table_placement_round2.sql"),
    ),
    (
        91,
        include_str!("../../df-persistence/migrations/0091_table_operator_reads.sql"),
    ),
    (
        92,
        include_str!("../../df-persistence/migrations/0092_finance_balance_cap_invariant.sql"),
    ),
    (
        93,
        include_str!("../../df-persistence/migrations/0093_finance_r5_invariants.sql"),
    ),
    (
        94,
        include_str!("../../df-persistence/migrations/0094_finance_r6_invariants.sql"),
    ),
    (
        95,
        include_str!("../../df-persistence/migrations/0095_finance_r8_invariants.sql"),
    ),
];

#[cfg(test)]
#[path = "database_deploy_tests.rs"]
mod deploy_tests;

#[cfg(test)]
mod pool_slot_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use super::LazySlots;

    struct FakeConn {
        id: usize,
        closed: Arc<AtomicBool>,
    }

    impl FakeConn {
        fn live(id: usize) -> (Self, Arc<AtomicBool>) {
            let closed = Arc::new(AtomicBool::new(false));
            (
                Self {
                    id,
                    closed: Arc::clone(&closed),
                },
                closed,
            )
        }

        fn is_live(&self) -> bool {
            !self.closed.load(Ordering::Acquire)
        }
    }

    #[tokio::test]
    async fn sequential_acquires_reuse_open_slot_without_dialing_unopened_slots() {
        let (first, _closed) = FakeConn::live(1);
        let pool = LazySlots::new(first, 3);
        let dials = AtomicUsize::new(0);

        for _ in 0..8 {
            let guard = pool
                .acquire(FakeConn::is_live, || async {
                    dials.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>(FakeConn::live(99).0)
                })
                .await
                .expect("reuses slot 0");
            assert_eq!(guard.as_ref().unwrap().id, 1);
        }
        assert_eq!(
            dials.load(Ordering::SeqCst),
            0,
            "sequential traffic must reuse already-open idle slot without dialing"
        );
    }

    #[tokio::test]
    async fn dial_failure_falls_back_to_waiting_on_already_open_slot() {
        let (first, _closed) = FakeConn::live(1);
        let pool = Arc::new(LazySlots::new(first, 3));
        let held = pool
            .acquire(FakeConn::is_live, || async {
                Err::<FakeConn, &str>("nope")
            })
            .await
            .expect("acquires slot 0");
        assert_eq!(held.as_ref().unwrap().id, 1);

        let dials = Arc::new(AtomicUsize::new(0));
        let pool_clone = Arc::clone(&pool);
        let dials_clone = Arc::clone(&dials);
        let waiter = tokio::spawn(async move {
            let guard = pool_clone
                .acquire(FakeConn::is_live, || async {
                    dials_clone.fetch_add(1, Ordering::SeqCst);
                    Err::<FakeConn, &str>("connection_limit_reached")
                })
                .await
                .expect("must fall back to waiting on open slot 0");
            guard.as_ref().unwrap().id
        });

        // Give the waiter a chance to fail dialing slot 1 and park on slot 0.
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        assert_eq!(dials.load(Ordering::SeqCst), 1);

        // Releasing slot 0 immediately unblocks the waiter without returning an error.
        drop(held);
        let got_id = waiter.await.unwrap();
        assert_eq!(got_id, 1);
    }

    #[tokio::test]
    async fn closed_slot_reconnects_automatically() {
        let (first, closed0) = FakeConn::live(1);
        let pool = LazySlots::new(first, 2);
        closed0.store(true, Ordering::Release);

        let guard = pool
            .acquire(FakeConn::is_live, || async {
                Ok::<_, ()>(FakeConn::live(2).0)
            })
            .await
            .expect("reconnects closed slot");
        assert_eq!(guard.as_ref().unwrap().id, 2);
    }
}
