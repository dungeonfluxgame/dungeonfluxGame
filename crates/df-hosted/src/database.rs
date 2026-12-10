//! Connection drivers remain owned; migrations are serialized and recorded transactionally.

use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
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
pub(crate) const DEFAULT_POOL_SIZE: usize = 8;

/// Bounded connection pool size for `TablePlacementDirectory` and `HostFunding`.
pub(crate) const SECONDARY_POOL_SIZE: usize = 4;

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

struct PoolSlot {
    connection: Option<Connection>,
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
    slots: Vec<Mutex<PoolSlot>>,
    next: AtomicUsize,
    origin: PoolOrigin,
}

/// Bounded PostgreSQL connection pool modeled on `df-persistence`'s `AccountStore` pool: fixed
/// round-robin slots with lazy opening, automatic reconnect on closed clients, and per-slot
/// mutex checkout so transaction-scoped advisory locks and row locks stay bound to one session.
#[derive(Clone)]
pub(crate) struct Pool(Arc<PoolInner>);

/// Checked-out connection from a [`Pool`]; returns the slot to the pool on drop.
pub(crate) struct PoolGuard<'a> {
    slot: MutexGuard<'a, PoolSlot>,
}

impl Deref for PoolGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.slot
            .connection
            .as_ref()
            .expect("pool guard always holds a live connection")
    }
}

impl DerefMut for PoolGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.slot
            .connection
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
            slots: vec![Mutex::new(PoolSlot {
                connection: Some(connection),
            })],
            next: AtomicUsize::new(0),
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
        let size = size.max(1);
        let mut slots = Vec::with_capacity(size);
        slots.push(Mutex::new(PoolSlot {
            connection: Some(first),
        }));
        for _ in 1..size {
            slots.push(Mutex::new(PoolSlot { connection: None }));
        }
        Ok(Self(Arc::new(PoolInner {
            slots,
            next: AtomicUsize::new(0),
            origin: PoolOrigin::Dial {
                config: Box::new(config),
                transport,
                role: role.map(str::to_owned),
            },
        })))
    }

    /// Checks out a connection slot round-robin, dialing or reconnecting if closed.
    pub(crate) async fn acquire(&self) -> Result<PoolGuard<'_>, DatabaseError> {
        let len = self.0.slots.len();
        let start = self.0.next.fetch_add(1, Ordering::Relaxed) % len;
        let mut slot = {
            let mut chosen = None;
            for offset in 0..len {
                let candidate = &self.0.slots[(start + offset) % len];
                if let Ok(guard) = candidate.try_lock() {
                    chosen = Some(guard);
                    break;
                }
            }
            match chosen {
                Some(guard) => guard,
                None => self.0.slots[start].lock().await,
            }
        };
        let needs_dial = match &slot.connection {
            Some(conn) => conn.client.is_closed(),
            None => true,
        };
        if needs_dial {
            match &self.0.origin {
                PoolOrigin::Single => {
                    if slot.connection.is_none() {
                        return Err(DatabaseError::Connect);
                    }
                }
                PoolOrigin::Dial {
                    config,
                    transport,
                    role,
                } => {
                    let fresh =
                        Connection::open_with_role(config, transport, role.as_deref()).await?;
                    slot.connection = Some(fresh);
                }
            }
        }
        Ok(PoolGuard { slot })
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
