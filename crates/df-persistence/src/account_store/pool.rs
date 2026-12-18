//! The account store's connections, opening, migration and the `with_client!` checkout.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tokio::{sync::Mutex, task::JoinHandle};
use tokio_postgres::{Client, Config};

use df_customer::{EmailGrantKey, StoreError, StoreResult};
use df_types::AccountId;

use crate::{
    account_closure::{self, ClosureParticipant, TimeoutPolicy, TimeoutRefusal},
    postgres_tls::{PostgresTransport, TransportRefusal, connect},
};

/// The migrations this store owns, in order (`planning/account-service-research.md` 5.1).
pub(super) const MIGRATIONS: [(i32, &str); 20] = [
    (5, include_str!("../../migrations/0005_accounts.sql")),
    (6, include_str!("../../migrations/0006_account_closure.sql")),
    (29, include_str!("../../migrations/0029_google_oauth.sql")),
    (
        30,
        include_str!("../../migrations/0030_personal_tenants.sql"),
    ),
    (
        32,
        include_str!("../../migrations/0032_integration_tokens.sql"),
    ),
    // The operator grants and their MFA enrolment, which the hosted operator console reads (#1974).
    (
        35,
        include_str!("../../migrations/0035_operator_access.sql"),
    ),
    (
        56,
        include_str!("../../migrations/0056_email_tombstone_and_trial_claim.sql"),
    ),
    (
        57,
        include_str!("../../migrations/0057_identity_link_unique.sql"),
    ),
    (
        60,
        include_str!("../../migrations/0060_identity_deletion_claim_and_trial_assertion.sql"),
    ),
    (
        63,
        include_str!("../../migrations/0063_identity_fence_and_trial_address.sql"),
    ),
    (
        67,
        include_str!("../../migrations/0067_identity_fence_and_claim_generation.sql"),
    ),
    (
        68,
        include_str!("../../migrations/0068_exclusive_trial_claim.sql"),
    ),
    (
        72,
        include_str!("../../migrations/0072_identity_claim_generation_sequence.sql"),
    ),
    (
        73,
        include_str!("../../migrations/0073_trial_retry_state.sql"),
    ),
    (
        75,
        include_str!("../../migrations/0075_identity_claim_generation_floor.sql"),
    ),
    (
        76,
        include_str!("../../migrations/0076_closure_completion_started.sql"),
    ),
    // Admin controls: capability and audit codes, suspensions, the reason store.
    (87, include_str!("../../migrations/0087_admin_controls.sql")),
    // Suspension tombstones and sign-up reviews (admin controls phase B).
    (
        88,
        include_str!("../../migrations/0088_suspension_tombstone.sql"),
    ),
    // Purging and record erasure delete suspension rows and sign-up reviews.
    (
        89,
        include_str!("../../migrations/0089_admin_purge_grants.sql"),
    ),
    // Reverse: the closing operation on the account row, `reverses` on the audit row.
    (90, include_str!("../../migrations/0090_staff_reverse.sql")),
];

/// The account store's ordered `(number, sql)` migrations, exported so the hosting stack's tests
/// can check which migration files this ledger owns.
pub fn account_migrations() -> &'static [(i32, &'static str)] {
    &MIGRATIONS
}
pub(super) const CONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
/// The account tables live in schema `accounts` of the shared hosted database (coordinator
/// launch decision 7: one database, a schema per owner).
pub(super) const SESSION_SETTINGS: &str = "SET statement_timeout = '5s'; SET lock_timeout = '5s'; \
    SET idle_in_transaction_session_timeout = '10s'; SET search_path TO accounts";
/// Postgres SQLSTATE for a unique-constraint violation.
pub(super) const UNIQUE_VIOLATION: &str = "23505";

/// Opening the store failed; nothing was migrated or the database was unreachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStoreOpenError {
    /// The transport policy refused the configuration (plaintext to a remote host, bad CA).
    Transport(TransportRefusal),
    Unreachable,
    MigrationFailed,
    /// The role's `transaction_timeout` default is not set, or is longer than the policy allows.
    TransactionTimeout(TimeoutRefusal),
    /// Another session of the same role with an application name other than this release's (or
    /// none) is connected:
    /// a previous release's retention and sign-up cleanup call the identity provider without the
    /// deletion claim, so every instance of it must be stopped before this release starts (see
    /// the upgrade order in `planning/versioning-policy.md`). Not checked under
    /// `TimeoutPolicy::NotChecked` (local development and tests).
    PreviousReleaseRunning,
    /// `TimeoutPolicy::NotChecked` was asked for a database that is not on this machine. The
    /// check is skipped only for local development.
    UncheckedTimeoutOnRemoteHost,
}

pub(super) struct Slot {
    pub(super) client: Option<Client>,
    pub(super) driver: Option<JoinHandle<()>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(driver) = self.driver.take() {
            driver.abort();
        }
    }
}

/// A fixed set of connections, each opened on first use and reopened after it closes.
pub(super) struct Pool {
    config: Config,
    transport: PostgresTransport,
    slots: Vec<Mutex<Slot>>,
    next: AtomicUsize,
}

pub(super) async fn begin_transaction(
    client: &mut Client,
) -> Result<tokio_postgres::Transaction<'_>, tokio_postgres::Error> {
    let transaction = client.transaction().await?;
    transaction
        .batch_execute("SET LOCAL transaction_timeout = '10s'")
        .await?;
    Ok(transaction)
}

impl Pool {
    pub(super) async fn connect(
        config: &Config,
        transport: &PostgresTransport,
    ) -> StoreResult<(Client, JoinHandle<()>)> {
        let (client, connection) =
            tokio::time::timeout(CONNECT_DEADLINE, connect(config, transport))
                .await
                .map_err(|_| StoreError::Unavailable)?
                .map_err(|_| StoreError::Unavailable)?;
        // The driver ends when the connection does; the closed client is replaced at the next
        // checkout. The end is audited (without the error text, which may name the server).
        let driver = tokio::spawn(async move {
            if connection.await.is_err() {
                df_observe::record_audit_line(
                    "account.store_connection_ended",
                    "ACCOUNT store_connection_ended".to_owned(),
                );
            }
        });
        client
            .batch_execute(SESSION_SETTINGS)
            .await
            .map_err(|_| StoreError::Unavailable)?;
        Ok((client, driver))
    }

    pub(super) async fn checkout(&self) -> StoreResult<tokio::sync::MutexGuard<'_, Slot>> {
        let len = self.slots.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed) % len;
        let mut slot =
            match (0..len).find_map(|offset| self.slots[(start + offset) % len].try_lock().ok()) {
                Some(guard) => guard,
                None => self.slots[start].lock().await,
            };
        if slot.client.as_ref().is_none_or(Client::is_closed) {
            let (client, driver) = Self::connect(&self.config, &self.transport).await?;
            if let Some(old) = slot.driver.replace(driver) {
                old.abort();
            }
            slot.client = Some(client);
        }
        Ok(slot)
    }
}

/// How long the release probe may take, connecting included.
const PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Ends the connection task when the probe is dropped, however it ends.
struct DriverGuard(JoinHandle<()>);

impl Drop for DriverGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Whether another session of `config`'s login carries an application name other than this
/// release's ([`crate::postgres_tls::APPLICATION_NAME`]): a previous release, a rolled-back
/// binary or a process of any other release, none of which is fenced against deleting provider
/// users (see [`AccountStoreOpenError::PreviousReleaseRunning`]). Every start asks it of each login
/// it is about to migrate or serve under, before any schema change; the whole probe, connecting
/// included, is bounded by five seconds and any failure to answer is `Unreachable`.
pub async fn previous_release_running(
    config: &Config,
    transport: &PostgresTransport,
) -> Result<bool, AccountStoreOpenError> {
    let probe = async {
        let (client, driver) = connect(config, transport)
            .await
            .map_err(|_| AccountStoreOpenError::Unreachable)?;
        let _driver = DriverGuard(tokio::spawn(async move {
            let _ended = driver.await;
        }));
        Ok::<_, AccountStoreOpenError>(other_release_sessions(&client).await? > 0)
    };
    tokio::time::timeout(PROBE_DEADLINE, probe)
        .await
        .map_err(|_| AccountStoreOpenError::Unreachable)?
}

/// The sessions of this login, other than this one, whose application name is not this
/// release's.
async fn other_release_sessions(client: &Client) -> Result<i64, AccountStoreOpenError> {
    client
        .query_one(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND usename = current_user \
             AND application_name <> $1 AND backend_type = 'client backend' \
             AND pid <> pg_backend_pid()",
            &[&crate::postgres_tls::APPLICATION_NAME],
        )
        .await
        .map_err(|_| AccountStoreOpenError::Unreachable)?
        .try_get(0)
        .map_err(|_| AccountStoreOpenError::Unreachable)
}

/// What the account store records about an account's trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrialStanding {
    /// The address already received a trial: the account never gets one.
    pub is_barred: bool,
    /// A request to grant the trial is waiting.
    pub is_due: bool,
    /// Nothing is left to do: granted, barred, closed (or no such account).
    pub is_settled: bool,
    /// Failed attempts since the last answer.
    pub failures: u32,
    /// No attempt may start before this time (milliseconds), after a failure.
    pub retry_after_ms: Option<u64>,
}

impl TrialStanding {
    fn settled() -> Self {
        Self {
            is_barred: false,
            is_due: false,
            is_settled: true,
            failures: 0,
            retry_after_ms: None,
        }
    }
}

/// The PostgreSQL account store. Clones share one pool.
#[derive(Clone)]
pub struct PostgresAccountStore {
    pub(super) pool: Arc<Pool>,
    pub(super) closure: Option<Arc<dyn ClosureParticipant>>,
    pub(super) email_grant_key: Option<Arc<EmailGrantKey>>,
}

impl PostgresAccountStore {
    /// Connects under `transport`, applies the account migrations once (serialized by an
    /// advisory lock), checks the role's `transaction_timeout` default against `timeout` and
    /// keeps at most `connections` connections.
    pub async fn open(
        config: Config,
        transport: PostgresTransport,
        connections: usize,
        timeout: TimeoutPolicy,
    ) -> Result<Self, AccountStoreOpenError> {
        crate::postgres_tls::check_transport(&config, &transport)
            .map_err(AccountStoreOpenError::Transport)?;
        if timeout == TimeoutPolicy::NotChecked && !crate::postgres_tls::all_hosts_loopback(&config)
        {
            return Err(AccountStoreOpenError::UncheckedTimeoutOnRemoteHost);
        }
        let pool = Pool {
            config,
            transport,
            slots: (0..connections.max(1))
                .map(|_| {
                    Mutex::new(Slot {
                        client: None,
                        driver: None,
                    })
                })
                .collect(),
            next: AtomicUsize::new(0),
        };
        {
            let mut slot = pool
                .checkout()
                .await
                .map_err(|_| AccountStoreOpenError::Unreachable)?;
            let client = slot
                .client
                .as_mut()
                .ok_or(AccountStoreOpenError::Unreachable)?;
            // Before anything is migrated: a previous release's session still connected means no
            // schema change may be made under it.
            if timeout != TimeoutPolicy::NotChecked {
                let previous = tokio::time::timeout(PROBE_DEADLINE, other_release_sessions(client))
                    .await
                    .map_err(|_| AccountStoreOpenError::Unreachable)??;
                if previous > 0 {
                    return Err(AccountStoreOpenError::PreviousReleaseRunning);
                }
            }
            // A runtime role cannot (and need not) migrate: when every migration is recorded
            // the DDL is skipped, and the migrator role applied it.
            if !is_migrated(client)
                .await
                .map_err(|_| AccountStoreOpenError::Unreachable)?
            {
                migrate(client)
                    .await
                    .map_err(|_| AccountStoreOpenError::MigrationFailed)?;
            }
            // The role default, read on a fresh connection: a setting changed in a session or a
            // transaction does not count.
            let reported: String = client
                .query_one("SELECT current_setting('transaction_timeout')", &[])
                .await
                .map_err(|_| AccountStoreOpenError::Unreachable)?
                .try_get(0)
                .map_err(|_| AccountStoreOpenError::Unreachable)?;
            account_closure::check_timeout(timeout, &reported)
                .map_err(AccountStoreOpenError::TransactionTimeout)?;
        }
        Ok(Self {
            pool: Arc::new(pool),
            closure: None,
            email_grant_key: None,
        })
    }

    /// Registers the campaign service's side of account closure. Hosted composition always
    /// does; without it no campaign exists as far as closure is concerned.
    pub fn with_closure_participant(mut self, participant: Arc<dyn ClosureParticipant>) -> Self {
        self.closure = Some(participant);
        self
    }

    /// Registers the service key that makes the email grant key (see [`EmailGrantKey`]) of an
    /// address, the value the finance ledger records when it grants a trial. Account creation
    /// from a verified address, verification, a confirmed address change and
    /// [`Self::backfill_verified_email_keys`] need it and fail `Unavailable` without it.
    pub fn with_email_grant_key(mut self, key: Arc<EmailGrantKey>) -> Self {
        self.email_grant_key = Some(key);
        self
    }

    /// Whether a deleted account's trial-granted address left a tombstone (tests only).
    #[cfg(test)]
    pub(super) async fn has_email_tombstone(&self, normalized_email: &str) -> StoreResult<bool> {
        let digest = self.grant_key_of(normalized_email)?;
        with_client!(self, client => {
            Ok(client
                .query_opt(
                    "SELECT 1 FROM email_tombstone WHERE email_digest = $1",
                    &[&&digest[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?
                .is_some())
        })
    }

    /// Whether this account is barred from a trial: when it got a verified address, that
    /// address had already received a trial, on a deleted account (a tombstone) or on another
    /// live one. The mark is sticky: later address changes do not clear it. Reading it for
    /// display is fine; admission to the trial is decided inside the grant transaction by
    /// `accounts.claim_trial`.
    pub async fn is_trial_barred(&self, account: AccountId) -> StoreResult<bool> {
        with_client!(self, client => {
            let row = client
                .query_opt(
                    "SELECT trial_barred FROM account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            row.map_or(Ok(false), |row| row.try_get(0).map_err(|_| StoreError::InvalidRecord))
        })
    }

    /// Fills `verified_email_key` for verified accounts made before it existed, so the trial
    /// claim can recognise their address. Run at startup; returns how many it filled. Each
    /// account is handled in its own transaction that locks the row, re-reads its address and
    /// writes only while the key is still unset, so a concurrent address change, closure or
    /// purge is never overwritten.
    pub async fn backfill_verified_email_keys(&self) -> StoreResult<u64> {
        let mut filled = 0;
        loop {
            let batch: Vec<Vec<u8>> = with_client!(self, client => {
                client
                    .query(
                        "SELECT account_id FROM account WHERE email_verified_at_ms IS NOT NULL \
                         AND email_normalized IS NOT NULL AND verified_email_key IS NULL \
                         ORDER BY account_id LIMIT 500",
                        &[],
                    )
                    .await
                    .map_err(|_| StoreError::Unavailable)?
                    .iter()
                    .map(|row| row.try_get(0).map_err(|_| StoreError::InvalidRecord))
                    .collect::<StoreResult<Vec<_>>>()
            })?;
            if batch.is_empty() {
                return Ok(filled);
            }
            let mut filled_in_batch = 0;
            for id in batch {
                let account = AccountId::from_bytes(&id).map_err(|_| StoreError::InvalidRecord)?;
                let done = with_client!(self, client => {
                    let transaction = begin_transaction(client)
                        .await
                        .map_err(|_| StoreError::Unavailable)?;
                    let address = transaction
                        .query_opt(
                            "SELECT email_normalized FROM account WHERE account_id = $1 \
                             AND email_verified_at_ms IS NOT NULL AND email_normalized IS NOT NULL \
                             AND verified_email_key IS NULL AND status <> 'closed' FOR UPDATE",
                            &[&&account.as_bytes()[..]],
                        )
                        .await
                        .map_err(|_| StoreError::Unavailable)?
                        .map(|row| row.try_get::<_, String>(0))
                        .transpose()
                        .map_err(|_| StoreError::InvalidRecord)?;
                    let wrote = match address {
                        Some(address) => {
                            record_verified_address_key(
                                &transaction,
                                account,
                                &address,
                                &self.grant_key_of(&address)?,
                                OnlyIfUnset::Yes,
                            )
                            .await?
                        }
                        None => false,
                    };
                    transaction.commit().await.map_err(|_| StoreError::Unknown)?;
                    Ok::<bool, StoreError>(wrote)
                })?;
                filled_in_batch += u64::from(done);
            }
            if filled_in_batch == 0 {
                return Ok(filled);
            }
            filled += filled_in_batch;
        }
    }

    /// Accounts whose trial is due: they got a verified address and no trial has been granted or
    /// refused yet, in account order. A verified account whose address key was never recorded, or
    /// was recorded for another address than it has now (an older release verified or changed the
    /// address after the startup backfill), is listed too, so the grant step can repair it. Barred
    /// and closed accounts are cleared from the list here, since no trial will be given to them; a
    /// closing account stays due (it may reopen) but is not listed.
    ///
    /// At most `limit` accounts come back, those after `after` in account order (`None` starts
    /// from the first), so a caller can walk the whole list in fixed-size batches.
    pub async fn accounts_due_for_trial(
        &self,
        limit: u32,
        after: Option<AccountId>,
        now_ms: u64,
    ) -> StoreResult<Vec<AccountId>> {
        with_client!(self, client => {
            client
                .execute(
                    "UPDATE account SET trial_due = false WHERE account_id IN \
                     (SELECT account_id FROM account WHERE trial_due \
                      AND (trial_barred OR status = 'closed') LIMIT $1)",
                    &[&i64::from(limit)],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            client
                .query(
                    "SELECT a.account_id FROM account a WHERE a.status = 'active' \
                     AND NOT a.trial_barred \
                     AND NOT EXISTS (SELECT 1 FROM account_suspension s \
                                     WHERE s.account_id = a.account_id AND s.ended_at_ms IS NULL) \
                     AND a.account_id > $2 \
                     AND (a.trial_retry_after_ms IS NULL OR a.trial_retry_after_ms <= $3) \
                     AND (a.trial_due OR (a.trial_granted_key IS NULL \
                                          AND a.email_verified_at_ms IS NOT NULL \
                                          AND a.email_normalized IS NOT NULL \
                                          AND (a.verified_email_key IS NULL \
                                               OR a.verified_key_address IS DISTINCT FROM \
                                                  a.email_normalized))) \
                     ORDER BY a.account_id LIMIT $1",
                    &[
                        &i64::from(limit),
                        &after.as_ref().map_or(&[][..], |id| &id.as_bytes()[..]),
                        &super::rows::to_i64(now_ms)?,
                    ],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?
                .iter()
                .map(|row| {
                    AccountId::from_bytes(
                        &row.try_get::<_, Vec<u8>>(0).map_err(|_| StoreError::InvalidRecord)?,
                    )
                    .map_err(|_| StoreError::InvalidRecord)
                })
                .collect()
        })
    }

    /// Clears the account's due mark once the trial step has an answer for `attempted`, the
    /// address key the attempt used. The mark is left alone when the account has since verified
    /// another address (that address raised its own request) and while the account is closing:
    /// a closing account was refused for that, not for its address, and keeps its request in
    /// case it reopens.
    pub async fn finish_trial_due(
        &self,
        account: AccountId,
        attempted: &[u8; 32],
    ) -> StoreResult<()> {
        with_client!(self, client => {
            client
                .execute(
                    "UPDATE account SET trial_due = false \
                     WHERE account_id = $1 AND verified_email_key = $2 AND status = 'active'",
                    &[&&account.as_bytes()[..], &&attempted[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            Ok(())
        })
    }

    /// Whether nothing is left to do for the account's trial: it was granted (its claim holds a
    /// key), the account is barred, or it is closed. A missing account reads as settled.
    pub async fn is_trial_settled(&self, account: AccountId) -> StoreResult<bool> {
        with_client!(self, client => {
            let row = client
                .query_opt(
                    "SELECT trial_barred OR trial_granted_key IS NOT NULL OR status = 'closed' \
                     FROM account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            row.map_or(Ok(true), |row| row.try_get(0).map_err(|_| StoreError::InvalidRecord))
        })
    }

    /// Makes `verified_email_key` the key of the account's current verified address and returns
    /// it, or `None` when the account has no verified address or is closed. A release that
    /// verified the address, or confirmed a change of it, without recording the key leaves it
    /// unset or describing an older address; this repairs that at the moment of use, in one
    /// locked transaction that also bars and marks the trial due exactly as verification does.
    pub async fn ensure_verified_email_key(
        &self,
        account: AccountId,
    ) -> StoreResult<Option<[u8; 32]>> {
        with_client!(self, client => {
            let transaction = begin_transaction(client)
                .await
                .map_err(|_| StoreError::Unavailable)?;
            let row = transaction
                .query_opt(
                    concat!(
                        "SELECT email_normalized, verified_email_key, verified_key_address",
                        "                      FROM account ",
                        "WHERE account_id = $1 AND email_verified_at_ms IS NOT NULL ",
                        "AND email_normalized IS NOT NULL AND status <> 'closed' FOR UPDATE",
                    ),
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let address: String = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
            let held: Option<Vec<u8>> = row.try_get(1).map_err(|_| StoreError::InvalidRecord)?;
            let held_for: Option<String> =
                row.try_get(2).map_err(|_| StoreError::InvalidRecord)?;
            let key = self.grant_key_of(&address)?;
            if held.as_deref() != Some(&key[..]) || held_for.as_deref() != Some(&address) {
                record_verified_address_key(&transaction, account, &address, &key, OnlyIfUnset::No)
                    .await?;
            }
            transaction.commit().await.map_err(|_| StoreError::Unknown)?;
            Ok(Some(key))
        })
    }

    /// Records on the account the trial the ledger already holds for it (a grant a release
    /// without the claim posted) and clears its request. `false` when the ledger holds no grant
    /// with a key for it.
    pub async fn settle_trial_from_ledger(&self, account: AccountId) -> StoreResult<bool> {
        with_client!(self, client => {
            let settled = client
                .execute(
                    "UPDATE account SET trial_granted_key = ledger_grant_key(account_id), \
                     trial_due = false WHERE account_id = $1 AND trial_granted_key IS NULL \
                     AND ledger_grant_key(account_id) IS NOT NULL",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            Ok(settled > 0)
        })
    }

    /// Everything the dashboard and the worker need to know about the account's trial, in one
    /// read: a missing account reads as settled.
    pub async fn trial_standing(&self, account: AccountId) -> StoreResult<TrialStanding> {
        with_client!(self, client => {
            let row = client
                .query_opt(
                    "SELECT trial_barred, trial_due, \
                     trial_barred OR trial_granted_key IS NOT NULL OR status = 'closed', \
                     trial_failures, trial_retry_after_ms FROM account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            let Some(row) = row else {
                return Ok(TrialStanding::settled());
            };
            let invalid = |_| StoreError::InvalidRecord;
            let failures: i32 = row.try_get(3).map_err(invalid)?;
            let retry_after: Option<i64> = row.try_get(4).map_err(invalid)?;
            Ok(TrialStanding {
                is_barred: row.try_get(0).map_err(invalid)?,
                is_due: row.try_get(1).map_err(invalid)?,
                is_settled: row.try_get(2).map_err(invalid)?,
                failures: u32::try_from(failures).map_err(|_| StoreError::InvalidRecord)?,
                retry_after_ms: retry_after.map(super::rows::to_u64).transpose()?,
            })
        })
    }

    /// Records one more failed trial attempt and pauses the next: `first_pause_ms`, doubling per
    /// earlier failure, never past `longest_pause_ms`. The write applies only while the account
    /// still has exactly `seen_failures` failures, the count the attempt began with, so a result
    /// that arrives after another attempt (or replica) moved the state on changes nothing; the
    /// answer is the new failure count, or `None` when it did not apply. The record is durable, so
    /// a restart or another replica sees the same status.
    pub async fn record_trial_failure(
        &self,
        account: AccountId,
        seen_failures: u32,
        now_ms: u64,
        first_pause_ms: u64,
        longest_pause_ms: u64,
    ) -> StoreResult<Option<u32>> {
        let now = super::rows::to_i64(now_ms)?;
        let pause_ms = first_pause_ms
            .saturating_mul(1_u64 << seen_failures.min(16))
            .min(longest_pause_ms);
        let retry_after_ms = now.saturating_add(i64::try_from(pause_ms).unwrap_or(i64::MAX));
        let seen = i32::try_from(seen_failures).map_err(|_| StoreError::InvalidRecord)?;
        with_client!(self, client => {
            let row = client
                .query_opt(
                    "UPDATE account SET trial_failures = trial_failures + 1, \
                     trial_retry_after_ms = $2 \
                     WHERE account_id = $1 AND trial_failures = $3 \
                     RETURNING trial_failures",
                    &[&&account.as_bytes()[..], &retry_after_ms, &seen],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            row.map(|row| {
                let failures: i32 = row.try_get(0).map_err(|_| StoreError::InvalidRecord)?;
                u32::try_from(failures).map_err(|_| StoreError::InvalidRecord)
            })
            .transpose()
        })
    }

    /// Ends the account's trial retry state after an attempt that began with `seen_failures`
    /// failures got its answer; a state another attempt has moved on is left alone.
    pub async fn clear_trial_failures(
        &self,
        account: AccountId,
        seen_failures: u32,
    ) -> StoreResult<()> {
        with_client!(self, client => {
            client
                .execute(
                    "UPDATE account SET trial_failures = 0, trial_retry_after_ms = NULL \
                     WHERE account_id = $1 AND trial_failures = $2 \
                     AND (trial_failures <> 0 OR trial_retry_after_ms IS NOT NULL)",
                    &[
                        &&account.as_bytes()[..],
                        &i32::try_from(seen_failures).map_err(|_| StoreError::InvalidRecord)?,
                    ],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            Ok(())
        })
    }

    /// Whether the account's trial is still waiting to be granted.
    pub async fn is_trial_due(&self, account: AccountId) -> StoreResult<bool> {
        with_client!(self, client => {
            let row = client
                .query_opt(
                    "SELECT trial_due FROM account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            row.map_or(Ok(false), |row| row.try_get(0).map_err(|_| StoreError::InvalidRecord))
        })
    }

    /// Bars the account's trial for good: the ledger refused it because its address already
    /// received one, so no later address change may start another request.
    pub async fn bar_trial(&self, account: AccountId) -> StoreResult<()> {
        with_client!(self, client => {
            client
                .execute(
                    "UPDATE account SET trial_barred = true, trial_due = false \
                     WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            Ok(())
        })
    }

    /// Bars the account's trial when the ledger, a tombstone or another account already holds the
    /// grant key of its recorded verified address. For an account whose claim was refused: the
    /// refusal may mean its address key was taken after the key was recorded.
    pub async fn bar_trial_if_address_key_taken(&self, account: AccountId) -> StoreResult<()> {
        with_client!(self, client => {
            client
                .execute(
                    "UPDATE account SET trial_barred = true, trial_due = false \
                     WHERE account_id = $1 AND verified_email_key IS NOT NULL AND NOT trial_barred \
                     AND (EXISTS (SELECT 1 FROM email_tombstone \
                                  WHERE email_digest = verified_email_key) \
                          OR EXISTS (SELECT 1 FROM account o \
                                     WHERE o.trial_granted_key = account.verified_email_key \
                                     AND o.account_id <> account.account_id) \
                          OR ledger_key_granted_to_another(verified_email_key, account_id))",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .map_err(|_| StoreError::Unavailable)?;
            Ok(())
        })
    }

    /// Records the grant key of the account's current verified address and bars the trial when
    /// that address already received one. Called in the transaction that gives the account a
    /// verified address (verification, reset proof, a confirmed address change, a verified
    /// provider sign-up).
    pub(super) async fn record_verified_address(
        &self,
        transaction: &tokio_postgres::Transaction<'_>,
        account: AccountId,
    ) -> StoreResult<()> {
        let address = transaction
            .query_opt(
                "SELECT email_normalized FROM account WHERE account_id = $1",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(|_| StoreError::Unavailable)?
            .map(|row| row.try_get::<_, Option<String>>(0))
            .transpose()
            .map_err(|_| StoreError::InvalidRecord)?
            .flatten();
        let Some(address) = address else {
            return Ok(());
        };
        record_verified_address_key(
            transaction,
            account,
            &address,
            &self.grant_key_of(&address)?,
            OnlyIfUnset::No,
        )
        .await
        .map(|_| ())
    }

    pub(super) fn grant_key_of(&self, normalized_email: &str) -> StoreResult<[u8; 32]> {
        self.email_grant_key
            .as_ref()
            .map(|key| key.digest(normalized_email))
            .ok_or(StoreError::Unavailable)
    }

    pub(super) fn participant(&self) -> Option<&dyn ClosureParticipant> {
        self.closure.as_deref()
    }
}

/// Whether [`record_verified_address_key`] may replace a key already stored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OnlyIfUnset {
    Yes,
    No,
}

/// Stores `key` as the grant key of the account's verified `address` and sets the sticky bar when
/// an
/// account already holds that key as its trial grant, a tombstone has it, or the ledger granted
/// it to another account. With [`OnlyIfUnset::Yes`] nothing is written over an existing key.
/// Returns whether a row was written.
pub(super) async fn record_verified_address_key(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    address: &str,
    key: &[u8; 32],
    only_if_unset: OnlyIfUnset,
) -> StoreResult<bool> {
    let written = transaction
        .execute(
            "UPDATE account SET verified_email_key = $2, verified_key_address = $4, \
             trial_barred = trial_barred \
             OR EXISTS (SELECT 1 FROM email_tombstone WHERE email_digest = $2) \
             OR EXISTS (SELECT 1 FROM account o WHERE o.trial_granted_key = $2 \
                        AND o.account_id <> $1) \
             OR ledger_key_granted_to_another($2, $1) \
             WHERE account_id = $1 AND ($3 OR verified_email_key IS NULL)",
            &[
                &&account.as_bytes()[..],
                &&key[..],
                &(only_if_unset == OnlyIfUnset::No),
                &address,
            ],
        )
        .await
        .map_err(|_| StoreError::Unavailable)?;
    if written > 0 {
        // An address that matches a suspension record is flagged for a staff review, never
        // refused automatically (admin controls, decision 4). The database clock dates the flag.
        transaction
            .execute(
                "INSERT INTO signup_review (account_id, flagged_at_ms) \
                 SELECT $1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint \
                 WHERE EXISTS (SELECT 1 FROM suspension_tombstone WHERE email_digest = $2) \
                 ON CONFLICT (account_id) DO NOTHING",
                &[&&account.as_bytes()[..], &&key[..]],
            )
            .await
            .map_err(|_| StoreError::Unavailable)?;
        transaction
            .execute(
                "UPDATE account SET trial_due = true WHERE account_id = $1 AND NOT trial_barred \
                 AND trial_granted_key IS NULL AND status <> 'closed' \
                 AND email_verified_at_ms IS NOT NULL",
                &[&&account.as_bytes()[..]],
            )
            .await
            .map_err(|_| StoreError::Unavailable)?;
    }
    Ok(written > 0)
}

async fn is_migrated(client: &Client) -> Result<bool, tokio_postgres::Error> {
    let table = client
        .query_one(
            "SELECT to_regclass('accounts.schema_migration') IS NOT NULL",
            &[],
        )
        .await?
        .try_get::<_, bool>(0)?;
    if !table {
        return Ok(false);
    }
    let applied: i64 = client
        .query_one(
            "SELECT count(*) FROM accounts.schema_migration WHERE version = ANY($1)",
            &[&MIGRATIONS.map(|(version, _)| version).as_slice()],
        )
        .await?
        .try_get(0)?;
    Ok(usize::try_from(applied).is_ok_and(|applied| applied >= MIGRATIONS.len()))
}

/// How long one migration attempt may wait for a lock before it gives the lock queue up. A
/// migration that waits behind a live transaction blocks every newer lock request on the same
/// table, including that transaction's own later statements; a short wait that is retried keeps
/// the migrator from ever holding up, or deadlocking with, live traffic.
const MIGRATION_LOCK_WAIT: &str = "500ms";
const MIGRATION_ATTEMPTS: u32 = 120;
const MIGRATION_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

/// Applies the missing migrations, each in its own transaction (so no migration holds one
/// migration's table locks while another asks for its own), serialized across instances by a
/// session advisory lock.
async fn migrate(client: &mut Client) -> Result<(), tokio_postgres::Error> {
    client
        .batch_execute("SELECT pg_advisory_lock(hashtext('df_accounts_migration'))")
        .await?;
    let applied = apply_missing(client).await;
    let released = client
        .batch_execute("SELECT pg_advisory_unlock(hashtext('df_accounts_migration'))")
        .await;
    applied.and(released)
}

async fn apply_missing(client: &mut Client) -> Result<(), tokio_postgres::Error> {
    client
        .batch_execute(
            "CREATE SCHEMA IF NOT EXISTS accounts; \
             CREATE TABLE IF NOT EXISTS accounts.schema_migration ( \
                 version integer PRIMARY KEY, applied_at timestamptz NOT NULL DEFAULT now())",
        )
        .await?;
    for (version, sql) in MIGRATIONS {
        let mut attempt = 1;
        loop {
            match apply_one(client, version, sql).await {
                Ok(()) => break,
                Err(error) if attempt < MIGRATION_ATTEMPTS && is_lock_conflict(&error) => {
                    attempt += 1;
                    tokio::time::sleep(MIGRATION_RETRY_PAUSE).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// A lock timeout or a deadlock the migration lost: nothing was applied, so it can try again.
fn is_lock_conflict(error: &tokio_postgres::Error) -> bool {
    error
        .code()
        .is_some_and(|code| matches!(code.code(), "55P03" | "40P01"))
}

async fn apply_one(
    client: &mut Client,
    version: i32,
    sql: &str,
) -> Result<(), tokio_postgres::Error> {
    let transaction = client.transaction().await?;
    transaction
        .batch_execute(&format!("SET LOCAL lock_timeout = '{MIGRATION_LOCK_WAIT}'"))
        .await?;
    let applied = transaction
        .query_opt(
            "SELECT 1 FROM schema_migration WHERE version = $1",
            &[&version],
        )
        .await?
        .is_some();
    if !applied {
        transaction.batch_execute(sql).await?;
        transaction
            .execute(
                "INSERT INTO schema_migration (version) VALUES ($1)",
                &[&version],
            )
            .await?;
    }
    transaction.commit().await
}

macro_rules! with_client {
    ($store:expr, $client:ident => $body:expr) => {{
        let mut slot = $store.pool.checkout().await?;
        let $client = slot
            .client
            .as_mut()
            .ok_or(df_customer::StoreError::Unavailable)?;
        $body
    }};
}
pub(super) use with_client;
