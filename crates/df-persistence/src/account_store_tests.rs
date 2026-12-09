//! The store contract on PostgreSQL, plus checks only a real database can make. Each test runs
//! in its own new database (`df_service_test_<time>_<random>`) on the owned scratch server named
//! by `DUNGEONFLUX_ACCOUNTS_PG_PORT` (host `DUNGEONFLUX_ACCOUNTS_PG_HOST`, default 127.0.0.1; user
//! `DUNGEONFLUX_ACCOUNTS_PG_USER`, default postgres), dropped at the end.

use std::sync::Arc;

use tokio_postgres::{Config, NoTls};

use df_customer::contract::{Fixture, Harness};

use super::PostgresAccountStore;
use crate::{
    account_closure::TimeoutPolicy,
    postgres_tls::{PostgresTransport, TransportRefusal},
};

/// Never these ports: the game's and the existing owned test servers.
const FORBIDDEN_PORTS: [u16; 4] = [0, 55517, 55439, 63309];

fn admin_config() -> Option<Config> {
    let Ok(port) = std::env::var("DUNGEONFLUX_ACCOUNTS_PG_PORT") else {
        eprintln!("SKIPPED: DUNGEONFLUX_ACCOUNTS_PG_PORT must name an owned scratch PostgreSQL");
        return None;
    };
    let port: u16 = port.parse().expect("scratch port");
    assert!(!FORBIDDEN_PORTS.contains(&port));
    let mut config = Config::new();
    config
        .host(std::env::var("DUNGEONFLUX_ACCOUNTS_PG_HOST").unwrap_or("127.0.0.1".into()))
        .port(port)
        .user(std::env::var("DUNGEONFLUX_ACCOUNTS_PG_USER").unwrap_or("postgres".into()))
        .dbname("postgres");
    Some(config)
}

async fn admin(config: &Config) -> tokio_postgres::Client {
    let (client, connection) = config.connect(NoTls).await.expect("scratch server");
    tokio::spawn(async move {
        let _ended = connection.await;
    });
    client
}

pub(super) struct PostgresFixture {
    admin: Config,
    database: String,
    store: Option<PostgresAccountStore>,
}

impl PostgresFixture {
    /// The configuration of this fixture's database, as the scratch administrator.
    pub(super) fn database_config(&self) -> Config {
        let mut config = self.admin.clone();
        config.dbname(&self.database);
        config
    }

    /// An administrator connection to this fixture's database.
    pub(super) async fn admin_client(&self) -> tokio_postgres::Client {
        admin(&self.database_config()).await
    }
}

impl Fixture for PostgresFixture {
    type Store = PostgresAccountStore;

    fn store(&self) -> PostgresAccountStore {
        self.store.clone().expect("store open until finish")
    }

    async fn finish(mut self) {
        // Close the store's connections before dropping its database.
        drop(self.store.take());
        admin(&self.admin)
            .await
            .batch_execute(&format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                self.database
            ))
            .await
            .expect("drop test database");
    }
}

/// A fresh migrated database, or `None` (SKIPPED) without a scratch server.
pub(super) async fn fresh_database() -> Option<PostgresFixture> {
    fresh_database_with(true).await
}

fn store_config_for_admin(config: &Config, database: &str) -> Config {
    let mut config = config.clone();
    config.dbname(database);
    config
}

/// `relax_provider_check` lets the fake provider's links in; the production schema refuses them.
pub(super) async fn fresh_database_with(relax_provider_check: bool) -> Option<PostgresFixture> {
    let config = admin_config()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // The clock alone can repeat between parallel tests; the counter cannot.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let database = format!("df_service_test_{nanos}_{}_{serial}", std::process::id());
    admin(&config)
        .await
        .batch_execute(&format!("CREATE DATABASE {database}"))
        .await
        .expect("create test database");
    let mut store_config = config.clone();
    store_config.dbname(&database);
    // The scratch administrator has no transaction_timeout default; the timeout policy is
    // tested on its own with the provisioned role.
    let store = PostgresAccountStore::open(
        store_config,
        PostgresTransport::PlaintextLoopbackOnly,
        4,
        TimeoutPolicy::NotChecked,
    )
    .await
    .expect("open account store")
    .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
        [7; 32],
    )))
    .with_closure_participant(Arc::new(super::closure_tests::TestCampaigns));
    store.test_batch(super::closure_tests::SCHEMA_SQL).await;
    if relax_provider_check {
        // Production allows one identity provider; tests that use the fake provider relax the
        // constraint in this scratch database only.
        admin(&store_config_for_admin(&config, &database))
            .await
            .batch_execute(
                "ALTER TABLE accounts.identity_link DROP CONSTRAINT identity_link_provider_check; \
                 ALTER TABLE accounts.identity_link ADD CONSTRAINT identity_link_provider_check \
                 CHECK (provider IN ('workos', 'fake'))",
            )
            .await
            .expect("relax the provider check in the scratch database");
    }
    Some(PostgresFixture {
        admin: config,
        database,
        store: Some(store),
    })
}

/// One test per contract scenario; each reports SKIPPED without a scratch server.
macro_rules! postgres_contract {
    ($($scenario:ident),+ $(,)?) => {
        $(
            #[test]
            fn $scenario() {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let Some(fixture) = fresh_database().await else {
                        return;
                    };
                    df_customer::contract::$scenario(fixture.store()).await;
                    fixture.finish().await;
                });
            }
        )+
    };
}

postgres_contract!(
    signup_verify_login_and_logout_work_end_to_end,
    a_double_submitted_signup_creates_one_account_and_one_message,
    signing_up_with_a_registered_address_looks_the_same_and_warns_its_owner,
    a_password_change_signs_out_other_devices_and_rotates_this_one,
    a_reset_link_works_once_within_fifteen_minutes_and_signs_out_everywhere,
    a_reset_for_an_unknown_address_sends_nothing,
    an_email_change_needs_both_addresses_to_confirm,
    the_old_address_can_cancel_an_email_change,
    signing_out_other_devices_keeps_this_one,
    one_account_cannot_revoke_or_see_another_accounts_sessions,
    closing_an_account_signs_out_and_logging_in_within_the_window_reopens_it,
    a_suspended_account_is_signed_out_and_cannot_sign_in_until_unsuspended,
    a_deleted_suspended_account_leaves_a_record_that_flags_a_new_sign_up,
    a_suspension_record_that_goes_takes_its_open_sign_up_flag,
    staff_reverse_pins_refuse_a_superseded_state,
    retention_deletes_a_closed_accounts_personal_data_after_the_window,
    a_provider_identity_links_once_per_account_and_provider_even_when_linked_at_once,
    an_export_holds_the_account_and_its_security_history_and_no_secrets,
    provider_signup_verify_login_and_logout_work_end_to_end,
    a_registered_address_signs_up_like_a_new_one_and_warns_its_owner_at_the_provider,
    a_wrong_password_and_an_unknown_address_look_alike_at_the_provider,
    a_provider_that_requires_its_own_verification_is_a_refused_sign_in_like_any_other,
    a_provider_that_does_not_require_verification_signs_an_unverified_person_in,
    a_provider_reset_works_once_and_signs_out_everywhere,
    a_provider_reset_for_an_unknown_address_sends_nothing,
    a_leftover_provider_user_is_replaced_and_a_verified_one_is_not,
    a_provider_outage_is_unavailable_and_a_lost_sign_up_answer_is_unknown,
    the_provider_checks_the_password_for_sensitive_actions_and_closing_deletes_its_user,
    password_and_email_changes_are_not_offered_while_the_provider_holds_them,
    an_operator_lookup_finds_an_account_by_exact_address_or_id_only,
    verifying_replaces_the_sign_up_password_issues_a_session_and_revokes_earlier_sessions,
    verifying_at_the_provider_replaces_its_password_and_a_refused_password_leaves_the_link,
    a_login_after_the_closing_window_does_not_reopen_the_account,
    a_login_that_read_the_clock_in_the_window_cannot_reopen_a_completing_account,
    closing_needs_a_fresh_proof_within_five_minutes,
    two_sign_ins_for_an_address_run_at_once_and_a_third_waits,
    a_data_check_holding_the_last_password_attempt_keeps_it_until_it_ends,
    a_sign_in_holding_the_last_password_attempt_keeps_it_until_it_ends,
    a_pass_closes_out_a_bounded_batch_and_the_next_pass_continues,
    a_provider_failure_keeps_one_account_and_the_pass_goes_on,
    provider_sign_up_takes_the_same_time_for_a_new_and_a_registered_address,
    local_passwords_are_refused_on_a_public_https_origin_unless_a_dev_flag_says_otherwise,
    a_second_provider_user_with_the_same_address_cannot_take_over_a_linked_account,
    a_slow_provider_reset_does_not_hold_up_the_mail_behind_it,
);

#[test]
fn stored_sessions_and_tokens_hold_digests_never_the_raw_secret() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let harness = Harness::start(fixture.store()).await;
        let (_caller, cookie) = harness.verified_account("robin@example.test").await;
        let raw: Vec<u8> = (0..cookie.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&cookie[index..index + 2], 16).unwrap())
            .collect();
        let mut config = admin_config().unwrap();
        config.dbname(&fixture.database);
        let client = admin(&config).await;
        let matching = client
            .query(
                "SELECT 1 FROM accounts.web_session WHERE token_digest = $1 OR csrf_secret = $1 \
                 UNION ALL SELECT 1 FROM accounts.account_token WHERE token_digest = $1",
                &[&raw],
            )
            .await
            .unwrap();
        assert!(matching.is_empty(), "a raw token was stored");
        let stored: i64 = client
            .query_one("SELECT count(*) FROM accounts.web_session", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(stored, 1);
        drop(client);
        drop(harness);
        fixture.finish().await;
    });
}

#[test]
fn opening_the_store_twice_applies_the_migration_once() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let mut config = admin_config().unwrap();
        config.dbname(&fixture.database);
        let again = PostgresAccountStore::open(
            config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            1,
            TimeoutPolicy::NotChecked,
        )
        .await;
        assert!(again.is_ok());
        drop(again);
        let client = admin(&config).await;
        let versions: i64 = client
            .query_one("SELECT count(*) FROM accounts.schema_migration", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            versions,
            i64::try_from(super::pool::MIGRATIONS.len()).unwrap(),
            "each migration is recorded once"
        );
        drop(client);
        fixture.finish().await;
    });
}

#[test]
fn signup_consent_is_persisted_with_the_account() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let harness = Harness::start(fixture.store()).await;
        assert_eq!(
            harness.sign_up("consent@example.test").await,
            df_customer::SignupOutcome::CheckYourEmail
        );
        let client = fixture.admin_client().await;
        let row = client
            .query_one(
                "SELECT adult_attested_at, terms_version, terms_accepted_at \
                 FROM accounts.account WHERE email_normalized = $1",
                &[&"consent@example.test"],
            )
            .await
            .unwrap();
        let adult_at: i64 = row.get(0);
        let terms_version: String = row.get(1);
        let terms_at: i64 = row.get(2);
        assert_eq!(adult_at, df_customer::contract::START_MS as i64);
        assert_eq!(terms_version, "terms-2026-10");
        assert_eq!(terms_at, adult_at);
        drop(client);
        drop(harness);
        fixture.finish().await;
    });
}

#[test]
fn a_stalled_account_statement_is_cut_off_by_transaction_timeout() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        assert!(
            fixture
                .store()
                .stalled_statement_is_cut_off()
                .await
                .unwrap()
        );
        fixture.finish().await;
    });
}

#[test]
fn opening_the_store_without_tls_to_a_remote_host_is_refused_before_connecting() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut config = Config::new();
    config
        .host("db.example.test")
        .port(25060)
        .user("doadmin")
        .dbname("df_service");
    let opened = runtime.block_on(PostgresAccountStore::open(
        config,
        PostgresTransport::PlaintextLoopbackOnly,
        1,
        TimeoutPolicy::NotChecked,
    ));
    assert!(matches!(
        opened,
        Err(super::AccountStoreOpenError::Transport(
            TransportRefusal::PlaintextToRemoteHost
        ))
    ));
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Takes a migrated scratch database back to before migrations 56 and 57.
const REWIND_TO_55_SQL: &str = "DROP INDEX accounts.identity_link_account_provider; \
     DROP TABLE accounts.identity_link_reconciled; \
     DROP TABLE accounts.email_tombstone; \
     DROP FUNCTION accounts.claim_trial(bytea, bytea); \
     DROP FUNCTION accounts.ledger_grant_key(bytea); \
     DROP FUNCTION accounts.ledger_key_granted_to_another(bytea, bytea); \
     ALTER TABLE accounts.account DROP COLUMN verified_email_key, \
     DROP COLUMN trial_granted_key, DROP COLUMN trial_barred, DROP COLUMN trial_due; \
     DELETE FROM accounts.schema_migration WHERE version IN (56, 57)";

#[test]
fn migrations_56_and_57_keep_the_earliest_identity_link_and_records_the_others() {
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let admin = fixture.admin_client().await;
        admin.batch_execute(REWIND_TO_55_SQL).await.unwrap();
        admin
            .batch_execute(
                "CREATE SCHEMA finance; \
                 CREATE TABLE finance.trial_grant(account_id bytea, email_grant_key bytea, \
                 granted_at_ms bigint); \
                 INSERT INTO accounts.account(account_id,status,credential_generation,\
                 created_at_ms) VALUES (decode(repeat('0b', 16), 'hex'),'closed',1,1); \
                 INSERT INTO finance.trial_grant VALUES (decode(repeat('0a', 16), 'hex'), \
                 decode(repeat('01', 32), 'hex'), 5), (decode(repeat('0b', 16), 'hex'), \
                 decode(repeat('02', 32), 'hex'), 6); \
                 INSERT INTO accounts.account(account_id,email_normalized,email_display,\
                 email_verified_at_ms,status,credential_generation,created_at_ms) \
                 VALUES (decode(repeat('0a', 16), 'hex'),'dup@example.test','dup@example.test',\
                 1,'active',1,1); \
                 INSERT INTO accounts.identity_link(provider,subject,account_id,linked_at_ms) \
                 VALUES ('workos','s-b',decode(repeat('0a', 16), 'hex'),20), \
                 ('workos','s-c',decode(repeat('0a', 16), 'hex'),10), \
                 ('workos','s-a',decode(repeat('0a', 16), 'hex'),10)",
            )
            .await
            .unwrap();
        let reopened = PostgresAccountStore::open(
            fixture.database_config(),
            PostgresTransport::PlaintextLoopbackOnly,
            1,
            TimeoutPolicy::NotChecked,
        )
        .await
        .expect("the migration reconciles duplicates instead of failing");
        drop(reopened);
        let kept: Vec<String> = admin
            .query("SELECT subject FROM accounts.identity_link", &[])
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(
            kept,
            ["s-a"],
            "earliest linked_at_ms, then smallest subject"
        );
        let moved: Vec<String> = admin
            .query(
                "SELECT subject FROM accounts.identity_link_reconciled ORDER BY subject",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(moved, ["s-b", "s-c"]);
        let granted: Vec<Option<Vec<u8>>> = admin
            .query(
                "SELECT trial_granted_key FROM accounts.account ORDER BY account_id",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(
            granted,
            [Some(vec![1; 32]), Some(vec![2; 32])],
            "existing grants are recorded on their accounts"
        );
        let tombstones: Vec<Vec<u8>> = admin
            .query("SELECT email_digest FROM accounts.email_tombstone", &[])
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert_eq!(
            tombstones,
            [vec![2; 32]],
            "only the closed account's grant becomes a tombstone"
        );
        assert!(
            admin
                .execute(
                    "INSERT INTO accounts.identity_link(provider,subject,account_id,linked_at_ms) \
                     VALUES ('workos','s-d',decode(repeat('0a', 16), 'hex'),30)",
                    &[],
                )
                .await
                .is_err(),
            "the unique index is in force"
        );
        drop(admin);
        fixture.finish().await;
    });
}

#[test]
fn a_link_waits_for_a_concurrent_address_change_and_is_then_stale() {
    use df_customer::{AccountStore, IdentityProviderKind::WorkOs, LinkOutcome, contract::Harness};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let mut mover = fixture.admin_client().await;
        let mover_pid = backend_pid(&mover).await;
        let change = mover.transaction().await.unwrap();
        change
            .execute(
                "UPDATE accounts.account SET email_normalized = 'moved@example.test', \
                 email_display = 'moved@example.test' WHERE account_id = $1",
                &[&&account.as_bytes()[..]],
            )
            .await
            .unwrap();
        let linking = tokio::spawn({
            let store = store.clone();
            async move {
                store
                    .link_identity(account, WorkOs, "subject", "robin@example.test", 5)
                    .await
            }
        });
        let watcher = fixture.admin_client().await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !linking.is_finished() {
            if blocked_by(&watcher, mover_pid, "INSERT INTO identity_link%").await == 1 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the link was never blocked by the address change"
            );
            tokio::task::yield_now().await;
        }
        assert!(
            !linking.is_finished(),
            "the link is held at the address change"
        );
        change.commit().await.unwrap();
        assert_eq!(linking.await.unwrap().unwrap(), LinkOutcome::Stale);
        assert!(store.identities_of(account).await.unwrap().is_empty());
        drop((watcher, mover));
        drop(harness);
        fixture.finish().await;
    });
}

const SECRET_KEY: [u8; 32] = [7; 32];

fn grant_key(address: &str) -> Vec<u8> {
    df_customer::EmailGrantKey::new(SECRET_KEY)
        .digest(address)
        .to_vec()
}

/// What the ledger does inside the grant's transaction.
async fn claim(
    admin: &tokio_postgres::Client,
    account: df_types::AccountId,
    address: &str,
) -> bool {
    admin
        .query_one(
            "SELECT accounts.claim_trial($1, $2)",
            &[&&account.as_bytes()[..], &grant_key(address)],
        )
        .await
        .unwrap()
        .get(0)
}

async fn change_address<S: df_customer::AccountStore + Clone>(
    harness: &df_customer::contract::Harness<S>,
    caller: &df_customer::Authenticated,
    old: &str,
    new: &str,
) {
    use df_customer::{
        EmailChangeDecision, MailPurpose,
        contract::{PASSWORD, client},
    };
    let sent = harness.mail.messages().len();
    harness
        .service
        .request_email_change(caller, PASSWORD, new, harness.operation())
        .await
        .unwrap();
    harness.mail.wait_for(sent + 2).await;
    let old_token = harness
        .mail
        .last_token(old, MailPurpose::EmailChangeOld)
        .unwrap();
    let new_token = harness
        .mail
        .last_token(new, MailPurpose::EmailChangeNew)
        .unwrap();
    for token in [&new_token, &old_token] {
        harness
            .service
            .confirm_email_change(token, EmailChangeDecision::Confirm, client(7))
            .await
            .unwrap();
    }
}

#[test]
fn the_trial_claim_needs_an_active_account_verified_at_exactly_that_address() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let has_ledger_role: bool = admin
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'df_finance')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        if has_ledger_role {
            admin.batch_execute("SET ROLE df_finance").await.unwrap();
            let denied = admin
                .query_one(
                    "SELECT accounts.claim_trial($1, $2)",
                    &[&&account.as_bytes()[..], &grant_key("robin@example.test")],
                )
                .await
                .expect_err("the ledger role reaches the claim only through its trigger");
            assert_eq!(
                denied.as_db_error().map(|error| error.code().code()),
                Some("42501")
            );
            assert!(
                admin
                    .query("SELECT 1 FROM accounts.account", &[])
                    .await
                    .is_err(),
                "and can read nothing in the accounts schema"
            );
            admin.batch_execute("RESET ROLE").await.unwrap();
        }
        assert!(!claim(&admin, account, "other@example.test").await);
        change_address(
            &harness,
            &caller,
            "robin@example.test",
            "moved@example.test",
        )
        .await;
        assert!(
            !claim(&admin, account, "robin@example.test").await,
            "the address the grant was computed for is gone"
        );
        assert!(claim(&admin, account, "moved@example.test").await);
        assert!(
            claim(&admin, account, "moved@example.test").await,
            "repeating the same claim is harmless"
        );
        let (second, _) = harness.verified_account("sam@example.test").await;
        harness
            .service
            .close(&second, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        assert!(
            !claim(&admin, second.account.id, "sam@example.test").await,
            "a closing account is not granted a trial"
        );
        fixture.finish().await;
    });
}

#[test]
fn an_address_that_received_a_trial_stays_barred_across_deletion_and_address_changes() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let day = 24 * 60 * 60_000;

        let (original, _) = harness.verified_account("robin@example.test").await;
        assert!(claim(&admin, original.account.id, "robin@example.test").await);
        change_address(
            &harness,
            &original,
            "robin@example.test",
            "robin2@example.test",
        )
        .await;
        let (ungranted, _) = harness.verified_account("sam@example.test").await;
        for caller in [&original, &ungranted] {
            harness
                .service
                .close(caller, df_customer::Reauthentication::Password(PASSWORD))
                .await
                .unwrap();
        }
        harness.clock.advance_ms(30 * day);
        harness.service.run_retention_pass().await;
        assert!(
            store
                .has_email_tombstone("robin@example.test")
                .await
                .unwrap(),
            "the address that received the trial is kept, not the one held at deletion"
        );
        assert!(
            !store
                .has_email_tombstone("robin2@example.test")
                .await
                .unwrap()
        );
        assert!(!store.has_email_tombstone("sam@example.test").await.unwrap());

        let (again, _) = harness.verified_account("robin@example.test").await;
        assert!(store.is_trial_barred(again.account.id).await.unwrap());
        assert!(!claim(&admin, again.account.id, "robin@example.test").await);
        change_address(&harness, &again, "robin@example.test", "fresh@example.test").await;
        assert!(store.is_trial_barred(again.account.id).await.unwrap());
        assert!(
            !claim(&admin, again.account.id, "fresh@example.test").await,
            "moving to a fresh address does not clear the bar"
        );

        let (moved, _) = harness.verified_account("robin2@example.test").await;
        assert!(!store.is_trial_barred(moved.account.id).await.unwrap());
        let (never_granted, _) = harness.verified_account("sam@example.test").await;
        assert!(claim(&admin, never_granted.account.id, "sam@example.test").await);
        fixture.finish().await;
    });
}

#[test]
fn a_second_live_account_at_a_granted_address_is_barred_before_it_can_move() {
    use df_customer::contract::Harness;
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (first, _) = harness.verified_account("robin@example.test").await;
        assert!(claim(&admin, first.account.id, "robin@example.test").await);
        change_address(
            &harness,
            &first,
            "robin@example.test",
            "elsewhere@example.test",
        )
        .await;
        let (second, _) = harness.verified_account("robin@example.test").await;
        assert!(store.is_trial_barred(second.account.id).await.unwrap());
        fixture.finish().await;
    });
}

#[test]
fn verified_accounts_made_before_the_grant_key_existed_are_filled_at_startup() {
    use df_customer::contract::Harness;
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        admin
            .execute(
                "UPDATE accounts.account SET verified_email_key = NULL WHERE account_id = $1",
                &[&&caller.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert!(!claim(&admin, caller.account.id, "robin@example.test").await);
        assert_eq!(store.backfill_verified_email_keys().await.unwrap(), 1);
        assert_eq!(store.backfill_verified_email_keys().await.unwrap(), 0);
        assert!(claim(&admin, caller.account.id, "robin@example.test").await);
        fixture.finish().await;
    });
}

#[test]
fn migrations_56_and_57_finish_while_a_provider_signup_is_in_flight() {
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let admin = fixture.admin_client().await;
        admin.batch_execute(REWIND_TO_55_SQL).await.unwrap();
        // A live signup: the account row first, the identity link after it, one transaction.
        let mut signup = fixture.admin_client().await;
        let signup_pid = backend_pid(&signup).await;
        let transaction = signup.transaction().await.unwrap();
        transaction
            .execute(
                "INSERT INTO accounts.account(account_id,email_normalized,email_display,\
                 status,credential_generation,created_at_ms) \
                 VALUES (decode(repeat('0c', 16), 'hex'),'live@example.test',\
                 'live@example.test','active',1,1)",
                &[],
            )
            .await
            .unwrap();
        let config = fixture.database_config();
        let migrating = tokio::spawn(async move {
            PostgresAccountStore::open(
                config,
                PostgresTransport::PlaintextLoopbackOnly,
                1,
                TimeoutPolicy::NotChecked,
            )
            .await
            .map(drop)
        });
        let watcher = fixture.admin_client().await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if blocked_by(&watcher, signup_pid, "%ADD COLUMN verified_email_key%").await > 0 {
                break;
            }
            if migrating.is_finished() {
                panic!("the migration ran past the signup: {:?}", migrating.await);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the migration never waited on the signup"
            );
            tokio::task::yield_now().await;
        }
        transaction
            .execute(
                "INSERT INTO accounts.identity_link(provider,subject,account_id,linked_at_ms) \
                 VALUES ('workos','live-subject',decode(repeat('0c', 16), 'hex'),1)",
                &[],
            )
            .await
            .unwrap();
        transaction.commit().await.unwrap();
        migrating
            .await
            .unwrap()
            .expect("the migration completes without a deadlock");
        let kept: i64 = admin
            .query_one(
                "SELECT count(*) FROM accounts.identity_link WHERE subject = 'live-subject'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(kept, 1, "the signup that was in flight keeps its link");
        drop((watcher, admin, signup));
        fixture.finish().await;
    });
}

#[test]
fn a_grant_posted_after_the_upgrade_by_a_release_without_the_claim_still_bars_the_address() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        admin
            .batch_execute(
                "CREATE SCHEMA finance; CREATE TABLE finance.trial_grant(account_id bytea, \
                 email_grant_key bytea, granted_at_ms bigint)",
            )
            .await
            .unwrap();
        let harness = Harness::start(store.clone()).await;
        let (old, _) = harness.verified_account("robin@example.test").await;
        // The earlier release posts the ledger grant and never touches the account row.
        admin
            .execute(
                "INSERT INTO finance.trial_grant VALUES ($1, $2, 1)",
                &[
                    &&old.account.id.as_bytes()[..],
                    &grant_key("robin@example.test"),
                ],
            )
            .await
            .unwrap();
        change_address(&harness, &old, "robin@example.test", "robin2@example.test").await;
        let (twin, _) = harness.verified_account("robin@example.test").await;
        assert!(
            store.is_trial_barred(twin.account.id).await.unwrap(),
            "the ledger says the address was granted to another account"
        );
        harness
            .service
            .close(&old, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert!(
            store
                .has_email_tombstone("robin@example.test")
                .await
                .unwrap(),
            "purge reads the grant from the ledger when the account never recorded it"
        );
        fixture.finish().await;
    });
}

#[test]
fn identities_set_aside_by_the_upgrade_block_purge_until_their_provider_user_is_deleted() {
    use df_customer::{
        AccountStore,
        IdentityProviderKind::WorkOs,
        contract::{Harness, PASSWORD},
    };
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        admin
            .execute(
                "INSERT INTO accounts.identity_link_reconciled VALUES ('workos','set-aside',$1,1)",
                &[&&account.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert_eq!(
            store.reconciled_identities_of(account).await.unwrap(),
            [(WorkOs, "set-aside".to_owned())]
        );
        harness
            .service
            .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert!(
            store
                .account(account)
                .await
                .unwrap()
                .unwrap()
                .email
                .is_some(),
            "not purged while a set-aside identity remains"
        );
        store
            .unlink_identity(account, WorkOs, "set-aside", None)
            .await
            .unwrap();
        harness.service.run_retention_pass().await;
        assert!(
            store
                .account(account)
                .await
                .unwrap()
                .unwrap()
                .email
                .is_none()
        );
        fixture.finish().await;
    });
}

#[test]
fn the_startup_backfill_never_writes_to_a_closed_or_purged_account() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        harness
            .service
            .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        admin
            .execute(
                "UPDATE accounts.account SET verified_email_key = NULL WHERE account_id = $1",
                &[&&caller.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert_eq!(store.backfill_verified_email_keys().await.unwrap(), 0);
        let key: Option<Vec<u8>> = admin
            .query_one(
                "SELECT verified_email_key FROM accounts.account WHERE account_id = $1",
                &[&&caller.account.id.as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert!(key.is_none(), "a purged account stays without a key");
        fixture.finish().await;
    });
}

#[test]
fn verification_marks_the_trial_due_until_it_is_claimed_or_the_account_is_barred() {
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = df_customer::contract::Harness::start(store.clone()).await;
        let (first, _) = harness.verified_account("robin@example.test").await;
        let (second, _) = harness.verified_account("sam@example.test").await;
        let mut due = store.accounts_due_for_trial(10, None, 0).await.unwrap();
        due.sort_by_key(|id| *id.as_bytes());
        let mut expected = [first.account.id, second.account.id];
        expected.sort_by_key(|id| *id.as_bytes());
        assert_eq!(
            due, expected,
            "verification is the step that makes a trial due"
        );
        assert!(claim(&admin, first.account.id, "robin@example.test").await);
        admin
            .execute(
                "UPDATE accounts.account SET trial_barred = true WHERE account_id = $1",
                &[&&second.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert!(
            store
                .accounts_due_for_trial(10, None, 0)
                .await
                .unwrap()
                .is_empty(),
            "a claimed trial and a barred account are no longer due"
        );
        fixture.finish().await;
    });
}

#[test]
fn two_verified_provider_sign_ins_held_at_the_link_write_cannot_both_take_one_account() {
    use df_customer::{
        AccountStore, LoginOutcome,
        contract::{Harness, client, provider_harness},
    };
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let plain = Harness::start(store.clone()).await;
        let (caller, _) = plain.verified_account("robin@example.test").await;
        let (harness, provider) = provider_harness(store.clone()).await;
        provider.add_user("robin@example.test", "the first long password", true);
        provider.add_user("robin@example.test", "the second long password", true);
        let admin = fixture.admin_client().await;
        let before = session_count(&admin).await;
        // The synchronization point: the account row is locked, so both sign-ins pass every
        // check and then wait at the guarded link insert, each on its own connection.
        let mut holder = fixture.admin_client().await;
        let holder_pid = backend_pid(&holder).await;
        let hold = holder.transaction().await.unwrap();
        hold.execute(
            "SELECT 1 FROM accounts.account WHERE account_id = $1 FOR UPDATE",
            &[&&caller.account.id.as_bytes()[..]],
        )
        .await
        .unwrap();
        let watcher = fixture.admin_client().await;
        let release = async {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if blocked_by(&watcher, holder_pid, "INSERT INTO identity_link%").await == 2 {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the sign-ins never both waited on the account row lock"
                );
                tokio::task::yield_now().await;
            }
            hold.commit().await.unwrap();
        };
        let (first, second, ()) = tokio::join!(
            harness
                .service
                .login("robin@example.test", "the first long password", client(1)),
            harness
                .service
                .login("robin@example.test", "the second long password", client(2)),
            release,
        );
        let outcomes = [first.unwrap(), second.unwrap()];
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LoginOutcome::SignedIn(_)))
                .count(),
            1,
            "exactly one sign-in wins the account"
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LoginOutcome::Refused))
                .count(),
            1
        );
        assert_eq!(
            store.identities_of(caller.account.id).await.unwrap().len(),
            1
        );
        assert_eq!(session_count(&admin).await, before + 1, "one new session");
        drop((watcher, holder, admin));
        fixture.finish().await;
    });
}

async fn session_count(admin: &tokio_postgres::Client) -> i64 {
    admin
        .query_one("SELECT count(*) FROM accounts.web_session", &[])
        .await
        .unwrap()
        .get(0)
}

async fn backend_pid(client: &tokio_postgres::Client) -> i32 {
    client
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0)
}

/// How many backends running a statement `LIKE` `statement` are blocked by backend `blocker`.
async fn blocked_by(watcher: &tokio_postgres::Client, blocker: i32, statement: &str) -> i64 {
    watcher
        .query_one(
            "SELECT count(*) FROM pg_stat_activity a WHERE a.datname = current_database() \
             AND a.query LIKE $2 AND $1 = ANY(pg_blocking_pids(a.pid))",
            &[&blocker, &statement],
        )
        .await
        .unwrap()
        .get(0)
}

/// The live-order writer of an upgrade: it writes `identity_link` first (the foreign key then
/// reads `account`), and asks for `account` again afterwards. A migration that kept waiting on
/// `account` would deadlock with it.
#[test]
fn the_migrations_do_not_deadlock_with_a_link_first_writer() {
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let admin = fixture.admin_client().await;
        admin.batch_execute(REWIND_TO_55_SQL).await.unwrap();
        admin
            .batch_execute(
                "INSERT INTO accounts.account(account_id,email_normalized,email_display,status,\
                 credential_generation,created_at_ms) VALUES (decode(repeat('0d', 16), 'hex'),\
                 'writer@example.test','writer@example.test','active',1,1)",
            )
            .await
            .unwrap();
        let mut writer = fixture.admin_client().await;
        let writer_pid = backend_pid(&writer).await;
        let transaction = writer.transaction().await.unwrap();
        transaction
            .execute(
                "INSERT INTO accounts.identity_link(provider,subject,account_id,linked_at_ms) \
                 VALUES ('workos','writer-subject',decode(repeat('0d', 16), 'hex'),1)",
                &[],
            )
            .await
            .unwrap();
        let config = fixture.database_config();
        let migrating = tokio::spawn(async move {
            PostgresAccountStore::open(
                config,
                PostgresTransport::PlaintextLoopbackOnly,
                1,
                TimeoutPolicy::NotChecked,
            )
            .await
            .map(drop)
        });
        let watcher = fixture.admin_client().await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while blocked_by(&watcher, writer_pid, "%ADD COLUMN verified_email_key%").await == 0 {
            assert!(!migrating.is_finished(), "the migration did not wait");
            assert!(
                std::time::Instant::now() < deadline,
                "the migration never waited on the writer"
            );
            tokio::task::yield_now().await;
        }
        // The writer now asks for `account` again, behind the migration's request.
        transaction
            .execute(
                "UPDATE accounts.account SET display_name = 'Writer' \
                 WHERE account_id = decode(repeat('0d', 16), 'hex')",
                &[],
            )
            .await
            .expect("the live writer is never made the deadlock victim");
        transaction.commit().await.unwrap();
        migrating
            .await
            .unwrap()
            .expect("the migration finishes once the writer is done");
        drop((watcher, admin, writer));
        fixture.finish().await;
    });
}

#[test]
fn the_due_mark_is_cleared_only_for_the_address_key_that_was_tried() {
    use df_customer::contract::Harness;
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let key = |address: &str| -> [u8; 32] {
            df_customer::EmailGrantKey::new(SECRET_KEY).digest(address)
        };
        assert!(store.is_trial_due(account).await.unwrap());
        // An attempt made for an address the account no longer has changes nothing.
        change_address(
            &harness,
            &caller,
            "robin@example.test",
            "moved@example.test",
        )
        .await;
        store
            .finish_trial_due(account, &key("robin@example.test"))
            .await
            .unwrap();
        assert!(
            store.is_trial_due(account).await.unwrap(),
            "the new address's own request survives a stale attempt"
        );
        store
            .finish_trial_due(account, &key("moved@example.test"))
            .await
            .unwrap();
        assert!(!store.is_trial_due(account).await.unwrap());
        fixture.finish().await;
    });
}

#[test]
fn a_closing_account_keeps_its_due_mark_and_a_barred_one_loses_it() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let harness = Harness::start(store.clone()).await;
        let (closing, _) = harness.verified_account("robin@example.test").await;
        let (barred, _) = harness.verified_account("sam@example.test").await;
        harness
            .service
            .close(&closing, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        store.bar_trial(barred.account.id).await.unwrap();
        assert!(
            store
                .accounts_due_for_trial(10, None, 0)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store.is_trial_due(closing.account.id).await.unwrap(),
            "a closing account may reopen, so its request stays"
        );
        assert!(!store.is_trial_due(barred.account.id).await.unwrap());
        fixture.finish().await;
    });
}

#[test]
fn closing_an_account_never_deletes_a_provider_user_now_linked_to_another_account() {
    use df_customer::{
        AccountStore,
        contract::{Harness, PASSWORD, provider_harness},
    };
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let plain = Harness::start(store.clone()).await;
        let (closing, _) = plain.verified_account("robin@example.test").await;
        let (other, _) = plain.verified_account("sam@example.test").await;
        let (harness, provider) = provider_harness(store.clone()).await;
        let mine = provider.add_user("mine@example.test", "a long enough password", true);
        let theirs = provider.add_user("theirs@example.test", "a long enough password", true);
        for (subject, account) in [(&mine, closing.account.id), (&theirs, closing.account.id)] {
            admin
                .execute(
                    "INSERT INTO accounts.identity_link_reconciled VALUES ('fake',$1,$2,1)",
                    &[subject, &&account.as_bytes()[..]],
                )
                .await
                .unwrap();
        }
        // Since the upgrade, the other account has linked the second subject.
        admin
            .execute(
                "INSERT INTO accounts.identity_link VALUES ('fake',$1,$2,2)",
                &[&theirs, &&other.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        plain
            .service
            .close(&closing, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert!(
            !provider.has_user("mine@example.test"),
            "the account's own provider user is deleted"
        );
        assert!(
            provider.has_user("theirs@example.test"),
            "a provider user another account now holds is left alone"
        );
        assert!(
            store
                .reconciled_identities_of(closing.account.id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .account(closing.account.id)
                .await
                .unwrap()
                .unwrap()
                .email
                .is_none(),
            "the closed account is purged"
        );
        fixture.finish().await;
    });
}

#[test]
fn a_closing_account_keeps_its_trial_request_through_a_refused_attempt_and_a_reopening() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let key = df_customer::EmailGrantKey::new(SECRET_KEY).digest("robin@example.test");
        harness
            .service
            .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        // An attempt that began before the closure is refused and finishes with this key.
        store.finish_trial_due(account, &key).await.unwrap();
        assert!(
            store.is_trial_due(account).await.unwrap(),
            "a refusal caused by closing does not clear the request"
        );
        // A request lost some other way is raised again when the account reopens.
        admin
            .execute(
                "UPDATE accounts.account SET trial_due = false WHERE account_id = $1",
                &[&&account.as_bytes()[..]],
            )
            .await
            .unwrap();
        harness.log_in("robin@example.test", PASSWORD).await;
        assert!(store.is_trial_due(account).await.unwrap());
        assert_eq!(
            store.accounts_due_for_trial(10, None, 0).await.unwrap(),
            vec![account]
        );
        fixture.finish().await;
    });
}

#[test]
fn a_verified_account_without_a_recorded_key_is_listed_and_its_key_is_made_current() {
    use df_customer::contract::Harness;
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let key = df_customer::EmailGrantKey::new(SECRET_KEY);
        // A previous release verified the address after the startup backfill: no key, no request.
        admin
            .execute(
                "UPDATE accounts.account SET verified_email_key = NULL, trial_due = false \
                 WHERE account_id = $1",
                &[&&account.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert_eq!(
            store.accounts_due_for_trial(10, None, 0).await.unwrap(),
            vec![account]
        );
        assert_eq!(
            store.ensure_verified_email_key(account).await.unwrap(),
            Some(key.digest("robin@example.test"))
        );
        assert!(store.is_trial_due(account).await.unwrap());
        // A previous release confirmed a change of address without updating the key.
        admin
            .execute(
                "UPDATE accounts.account SET verified_email_key = $2 WHERE account_id = $1",
                &[
                    &&account.as_bytes()[..],
                    &&key.digest("older@example.test")[..],
                ],
            )
            .await
            .unwrap();
        assert_eq!(
            store.ensure_verified_email_key(account).await.unwrap(),
            Some(key.digest("robin@example.test"))
        );
        assert!(!store.is_trial_settled(account).await.unwrap());
        store.bar_trial(account).await.unwrap();
        assert!(store.is_trial_settled(account).await.unwrap());
        fixture.finish().await;
    });
}

#[test]
fn a_deletion_claim_belongs_to_one_worker_and_fences_every_writer_of_the_subject() {
    use df_customer::contract::Harness;
    use df_customer::{AccountStore, IdentityDeletion, IdentityProviderKind, LinkOutcome};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (closing, _) = harness.verified_account("robin@example.test").await;
        harness
            .service
            .close(
                &closing,
                df_customer::Reauthentication::Password(df_customer::contract::PASSWORD),
            )
            .await
            .unwrap();
        // Retention reads the clock after the window ended.
        let due = df_customer::contract::START_MS + 31 * 24 * 60 * 60_000;
        let (other, _) = harness.verified_account("sam@example.test").await;
        let provider = IdentityProviderKind::Fake;
        let (closing, other) = (closing.account.id, other.account.id);
        let claim = |account: Option<df_types::AccountId>, subject: &str, now: u64| {
            let store = store.clone();
            let subject = subject.to_owned();
            async move {
                store
                    .claim_identity_deletion(account, provider, &subject, due + now)
                    .await
                    .unwrap()
            }
        };
        let generation = |answer: IdentityDeletion| match answer {
            IdentityDeletion::Ours { generation } => generation,
            other => panic!("expected the claim, got {other:?}"),
        };
        // A subject the closing account does not record is not its to delete.
        assert_eq!(
            claim(Some(closing), "s1", 10).await,
            IdentityDeletion::HeldByAnother
        );
        admin
            .execute(
                "INSERT INTO accounts.identity_link_reconciled VALUES ('fake','s1',$1,1)",
                &[&&closing.as_bytes()[..]],
            )
            .await
            .unwrap();
        let first = generation(claim(Some(closing), "s1", 10).await);
        // One worker holds it: a second is told so, even for the same account, until the lease
        // passes, and another account cannot take it at all.
        assert_eq!(claim(Some(closing), "s1", 20).await, IdentityDeletion::Busy);
        assert_eq!(
            claim(Some(other), "s1", 20).await,
            IdentityDeletion::NotDue,
            "an account that is not closing has nothing to delete"
        );
        let second = generation(claim(Some(closing), "s1", 10 + 5 * 60_000).await);
        assert!(second > first, "a takeover starts a new generation");
        // The first worker wakes up late: its completion is stale and removes nothing.
        assert!(
            !store
                .unlink_identity(closing, provider, "s1", Some(first))
                .await
                .unwrap()
        );
        // Every writer is refused the subject, the database trigger included.
        assert_eq!(
            store
                .link_identity(other, provider, "s1", "sam@example.test", 5)
                .await
                .unwrap(),
            LinkOutcome::Conflict
        );
        let refused = admin
            .execute(
                "INSERT INTO accounts.identity_link VALUES ('fake','s1',$1,2)",
                &[&&other.as_bytes()[..]],
            )
            .await
            .expect_err("a writer that knows nothing of the fence is refused by the database");
        assert_eq!(
            refused.as_db_error().and_then(|db| db.constraint()),
            Some("identity_subject_being_deleted")
        );
        // The confirmed deletion drops the archived link in one transaction and leaves the claim
        // as an ownerless tombstone, so a login still holding the subject cannot persist it.
        assert!(
            store
                .unlink_identity(closing, provider, "s1", Some(second))
                .await
                .unwrap()
        );
        let rows: (i64, i64) = {
            let row = admin
                .query_one(
                    "SELECT (SELECT count(*) FROM accounts.identity_link_reconciled), \
                     (SELECT count(*) FROM accounts.identity_deletion_claim \
                      WHERE account_id IS NULL AND confirmed_at_ms IS NOT NULL)",
                    &[],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        };
        assert_eq!(rows, (0, 1));
        assert_eq!(
            store
                .link_identity(other, provider, "s1", "sam@example.test", 6)
                .await
                .unwrap(),
            LinkOutcome::Conflict,
            "the deleted subject can never be linked again"
        );
        // A leftover provider user no account records: claimable once, refused to a link, and
        // confirmed (a tombstone) only when its deletion is confirmed.
        let orphan = generation(claim(None, "orphan", 40).await);
        assert_eq!(claim(None, "orphan", 41).await, IdentityDeletion::Busy);
        assert_eq!(
            store
                .link_identity(closing, provider, "orphan", "robin@example.test", 7)
                .await
                .unwrap(),
            LinkOutcome::Conflict
        );
        assert!(
            store
                .confirm_identity_deletion(provider, "orphan", orphan)
                .await
                .unwrap()
        );
        assert!(
            !store
                .confirm_identity_deletion(provider, "orphan", orphan + 1)
                .await
                .unwrap()
        );
        fixture.finish().await;
    });
}

#[test]
fn many_workers_claiming_one_subject_while_a_link_races_leave_exactly_one_owner() {
    use df_customer::contract::Harness;
    use df_customer::{AccountStore, IdentityDeletion, IdentityProviderKind, LinkOutcome};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (closing, _) = harness.verified_account("robin@example.test").await;
        harness
            .service
            .close(
                &closing,
                df_customer::Reauthentication::Password(df_customer::contract::PASSWORD),
            )
            .await
            .unwrap();
        // Retention reads the clock after the window ended.
        let due = df_customer::contract::START_MS + 31 * 24 * 60 * 60_000;
        let (other, _) = harness.verified_account("sam@example.test").await;
        let (closing, other) = (closing.account.id, other.account.id);
        let provider = IdentityProviderKind::Fake;
        for round in 0..16 {
            let subject = format!("race-{round}");
            admin
                .execute(
                    "INSERT INTO accounts.identity_link_reconciled VALUES ('fake',$1,$2,1)",
                    &[&subject, &&closing.as_bytes()[..]],
                )
                .await
                .unwrap();
            let (first, second, third, linked) = tokio::join!(
                store.claim_identity_deletion(Some(closing), provider, &subject, due + 10),
                store.claim_identity_deletion(Some(closing), provider, &subject, due + 10),
                store.claim_identity_deletion(None, provider, &subject, due + 10),
                store.link_identity(other, provider, &subject, "sam@example.test", 9),
            );
            let owners = [first.unwrap(), second.unwrap(), third.unwrap()]
                .iter()
                .filter(|answer| matches!(answer, IdentityDeletion::Ours { .. }))
                .count();
            assert!(owners <= 1, "round {round}: two workers own one deletion");
            assert!(
                owners == 0 || linked.unwrap() != LinkOutcome::Linked,
                "round {round}: the provider user would be deleted under a live link"
            );
            store
                .unlink_identity(closing, provider, &subject, None)
                .await
                .unwrap();
            store
                .unlink_identity(other, provider, &subject, None)
                .await
                .unwrap();
        }
        fixture.finish().await;
    });
}

/// Fails when `needle` appears in any text, JSON or bytea column of the tables of `schemas`.
pub(super) async fn assert_nowhere_in(
    admin: &tokio_postgres::Client,
    schemas: &[&str],
    needle: &str,
) {
    let columns = admin
        .query(
            "SELECT table_schema, table_name, column_name FROM information_schema.columns c \
             WHERE table_schema = ANY($1) AND data_type IN ('text', 'character varying', \
             'jsonb', 'json', 'bytea') AND EXISTS (SELECT 1 FROM information_schema.tables t \
             WHERE t.table_schema = c.table_schema AND t.table_name = c.table_name \
             AND t.table_type = 'BASE TABLE')",
            &[&schemas],
        )
        .await
        .unwrap();
    for column in columns {
        let (schema, table, name): (String, String, String) =
            (column.get(0), column.get(1), column.get(2));
        let found: i64 = admin
            .query_one(
                &format!(
                    "SELECT count(*) FROM \"{schema}\".\"{table}\" \
                     WHERE \"{name}\"::text ILIKE $1"
                ),
                &[&format!("%{needle}%")],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(found, 0, "{needle} left in {schema}.{table}.{name}");
    }
}

#[test]
fn a_purged_account_leaves_no_plaintext_address_anywhere_in_the_accounts_schema() {
    use df_customer::contract::{Harness, PASSWORD};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        harness
            .service
            .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert_eq!(
            admin
                .query_one(
                    "SELECT status FROM accounts.account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .unwrap()
                .get::<_, String>(0),
            "closed"
        );
        assert_nowhere_in(&admin, &["accounts"], "robin").await;
        fixture.finish().await;
    });
}

#[test]
fn only_a_confirmed_deletion_ends_the_fence_which_stays_as_a_tombstone_until_swept() {
    use df_customer::contract::{PASSWORD, provider_harness};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let (harness, provider) = provider_harness(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        harness
            .service
            .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        harness.clock.advance_ms(30 * 24 * 60 * 60_000);
        let claims = async || -> (i64, i64) {
            let row = admin
                .query_one(
                    "SELECT count(*), count(*) FILTER (WHERE confirmed_at_ms IS NOT NULL) \
                     FROM accounts.identity_deletion_claim",
                    &[],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        };
        // No answer proves the user is still there (a 503 can follow a committed delete), so a
        // refusal, a lost answer and a deadline all keep the claim, unconfirmed.
        provider.fail_next(df_customer::IdentityFailure::Unavailable);
        harness.service.run_retention_pass().await;
        assert_eq!(claims().await, (1, 0));
        harness.service.run_retention_pass().await;
        assert_eq!(
            claims().await,
            (1, 0),
            "within the lease no other pass proceeds"
        );
        assert!(provider.has_user("robin@example.test"));
        harness
            .clock
            .advance_ms(df_customer::IDENTITY_CLAIM_LEASE_MS);
        provider.fail_next(df_customer::IdentityFailure::Unknown);
        harness.service.run_retention_pass().await;
        assert_eq!(claims().await, (1, 0));
        // After the next lease the pass takes the claim over and the deletion is confirmed: the
        // claim stays as a tombstone, with no owner.
        harness
            .clock
            .advance_ms(df_customer::IDENTITY_CLAIM_LEASE_MS);
        harness.service.run_retention_pass().await;
        assert_eq!(claims().await, (1, 1));
        assert!(!provider.has_user("robin@example.test"));
        // The tombstone outlasts any login that was holding the subject, then retention sweeps
        // it.
        harness.clock.advance_ms(25 * 60 * 60_000);
        harness.service.run_retention_pass().await;
        assert_eq!(claims().await, (0, 0));
        fixture.finish().await;
    });
}

#[test]
fn a_takeover_never_answers_ours_when_the_old_holders_completion_wins_the_race() {
    use df_customer::contract::Harness;
    use df_customer::{AccountStore, IdentityDeletion, IdentityProviderKind};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let (closing, _) = harness.verified_account("robin@example.test").await;
        harness
            .service
            .close(
                &closing,
                df_customer::Reauthentication::Password(df_customer::contract::PASSWORD),
            )
            .await
            .unwrap();
        // Retention reads the clock after the window ended.
        let due = df_customer::contract::START_MS + 31 * 24 * 60 * 60_000;
        let closing = closing.account.id;
        let provider = IdentityProviderKind::Fake;
        for round in 0..16 {
            let subject = format!("takeover-{round}");
            admin
                .execute(
                    "INSERT INTO accounts.identity_link_reconciled VALUES ('fake',$1,$2,1)",
                    &[&subject, &&closing.as_bytes()[..]],
                )
                .await
                .unwrap();
            let IdentityDeletion::Ours { generation: old } = store
                .claim_identity_deletion(Some(closing), provider, &subject, due)
                .await
                .unwrap()
            else {
                panic!("the first claim is ours");
            };
            let (taken, completed) = tokio::join!(
                store.claim_identity_deletion(
                    Some(closing),
                    provider,
                    &subject,
                    due + df_customer::IDENTITY_CLAIM_LEASE_MS
                ),
                store.unlink_identity(closing, provider, &subject, Some(old)),
            );
            let live: i64 = admin
                .query_one(
                    "SELECT count(*) FROM accounts.identity_deletion_claim \
                     WHERE subject = $1 AND confirmed_at_ms IS NULL",
                    &[&subject],
                )
                .await
                .unwrap()
                .get(0);
            match (taken.unwrap(), completed.unwrap()) {
                (IdentityDeletion::Ours { .. }, false) => {
                    assert_eq!(live, 1, "round {round}: ownership comes with a live claim");
                }
                (IdentityDeletion::Busy | IdentityDeletion::HeldByAnother, true) => {
                    assert_eq!(live, 0, "round {round}: the completion confirmed it");
                }
                other => panic!("round {round}: {other:?}"),
            }
        }
        fixture.finish().await;
    });
}

#[test]
fn a_store_opened_under_a_deployed_policy_refuses_while_a_previous_release_is_connected() {
    use TimeoutPolicy as Policy;
    runtime().block_on(async {
        let Some(config) = admin_config() else {
            return;
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let database = format!("df_release_check_{nanos}_{}", std::process::id());
        let server = admin(&config).await;
        server
            .batch_execute(&format!("CREATE DATABASE {database}"))
            .await
            .unwrap();
        server
            .batch_execute(&format!(
                "ALTER DATABASE {database} SET transaction_timeout = '10s'"
            ))
            .await
            .unwrap();
        let mut scratch = config.clone();
        scratch.dbname(&database);
        // A session that carries no application name, as a previous release's does.
        let previous = admin(&scratch).await;
        let refused = PostgresAccountStore::open(
            scratch.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            Policy::AtMostMs(10_000),
        )
        .await;
        assert!(matches!(
            refused,
            Err(super::AccountStoreOpenError::PreviousReleaseRunning)
        ));
        let schema: bool = previous
            .query_one("SELECT to_regnamespace('accounts') IS NOT NULL", &[])
            .await
            .unwrap()
            .get(0);
        assert!(!schema, "the refusal came before any migration");
        assert!(
            super::previous_release_running(&scratch, &PostgresTransport::PlaintextLoopbackOnly)
                .await
                .unwrap()
        );
        drop(previous);
        // Its connection is gone; this release's own stamped connections are not "previous".
        let store = PostgresAccountStore::open(
            scratch.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            Policy::AtMostMs(10_000),
        )
        .await
        .expect("nothing else is connected");
        drop(store);
        server
            .batch_execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    });
}

#[test]
fn a_reopening_and_a_deletion_claim_of_one_account_never_both_succeed() {
    use df_customer::contract::{Harness, PASSWORD};
    use df_customer::{AccountStore, IdentityDeletion, IdentityProviderKind};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let harness = Harness::start(store.clone()).await;
        let provider = IdentityProviderKind::Fake;
        let day = 24 * 60 * 60_000;
        for round in 0..6 {
            harness.clock.advance_ms(2 * 60 * 60_000);
            let (caller, _) = harness
                .verified_account(&format!("round{round}@example.test"))
                .await;
            let account = caller.account.id;
            harness
                .service
                .close(&caller, df_customer::Reauthentication::Password(PASSWORD))
                .await
                .unwrap();
            let subject = format!("reopen-{round}");
            admin
                .execute(
                    "INSERT INTO accounts.identity_link VALUES ('fake',$1,$2,1)",
                    &[&subject, &&account.as_bytes()[..]],
                )
                .await
                .unwrap();
            let closed_at = df_customer::contract::START_MS + 2 * 60 * 60_000 * (round + 1);
            // The login read the clock before the window ended; retention read it after.
            let (claimed, reopened) = tokio::join!(
                store.claim_identity_deletion(
                    Some(account),
                    provider,
                    &subject,
                    closed_at + 31 * day
                ),
                store.reopen_account(account, closed_at + day, None),
            );
            let status: String = admin
                .query_one(
                    "SELECT status FROM accounts.account WHERE account_id = $1",
                    &[&&account.as_bytes()[..]],
                )
                .await
                .unwrap()
                .get(0);
            let claims: i64 = admin
                .query_one(
                    "SELECT count(*) FROM accounts.identity_deletion_claim WHERE subject = $1",
                    &[&subject],
                )
                .await
                .unwrap()
                .get(0);
            match (claimed.unwrap(), reopened.unwrap()) {
                (IdentityDeletion::Ours { .. }, false) => {
                    assert_eq!((status.as_str(), claims), ("closing", 1), "round {round}");
                }
                (IdentityDeletion::NotDue, true) => {
                    assert_eq!((status.as_str(), claims), ("active", 0), "round {round}");
                }
                other => panic!("round {round}: a reopened login would be deleted: {other:?}"),
            }
        }
        fixture.finish().await;
    });
}

#[test]
fn trial_retry_writes_land_pause_and_apply_only_to_the_state_the_attempt_began_with() {
    use df_customer::contract::Harness;
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let harness = Harness::start(store.clone()).await;
        let (caller, _) = harness.verified_account("robin@example.test").await;
        let account = caller.account.id;
        let now = 1_000_000;
        assert_eq!(
            store
                .record_trial_failure(account, 0, now, 30_000, 900_000)
                .await
                .unwrap(),
            Some(1)
        );
        let standing = store.trial_standing(account).await.unwrap();
        assert_eq!(
            (standing.failures, standing.retry_after_ms),
            (1, Some(now + 30_000))
        );
        // A second attempt that began before the first result landed does not write over it.
        assert_eq!(
            store
                .record_trial_failure(account, 0, now + 5, 30_000, 900_000)
                .await
                .unwrap(),
            None
        );
        // The pause doubles per earlier failure and never passes the longest.
        for (seen, pause) in [
            (1, 60_000),
            (2, 120_000),
            (3, 240_000),
            (4, 480_000),
            (5, 900_000),
        ] {
            store
                .record_trial_failure(account, seen, now, 30_000, 900_000)
                .await
                .unwrap();
            assert_eq!(
                store.trial_standing(account).await.unwrap().retry_after_ms,
                Some(now + pause)
            );
        }
        // The due list leaves the account out until its pause is over.
        assert!(
            store
                .accounts_due_for_trial(10, None, now + 1)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .accounts_due_for_trial(10, None, now + 900_000)
                .await
                .unwrap(),
            vec![account]
        );
        // A clear for a state that has moved on is ignored; the matching one ends it.
        store.clear_trial_failures(account, 1).await.unwrap();
        assert_eq!(store.trial_standing(account).await.unwrap().failures, 6);
        store.clear_trial_failures(account, 6).await.unwrap();
        let cleared = store.trial_standing(account).await.unwrap();
        assert_eq!((cleared.failures, cleared.retry_after_ms), (0, None));
        fixture.finish().await;
    });
}

#[test]
fn an_orphan_deletion_whose_answer_was_lost_is_repeated_and_confirmed_by_retention() {
    use df_customer::contract::provider_harness;
    use df_customer::{AccountStore, IdentityDeletion, IdentityProviderKind};
    runtime().block_on(async {
        let Some(fixture) = fresh_database().await else {
            return;
        };
        let store = fixture.store();
        let admin = fixture.admin_client().await;
        let (harness, _provider) = provider_harness(store.clone()).await;
        // The earlier cleanup claimed the subject and then lost the provider's answer: the user
        // may be gone, and the claim was never confirmed.
        let now = df_customer::contract::START_MS;
        let claimed = store
            .claim_identity_deletion(None, IdentityProviderKind::Fake, "lost-answer", now)
            .await
            .unwrap();
        assert!(matches!(claimed, IdentityDeletion::Ours { .. }));
        let state = async || -> (i64, i64) {
            let row = admin
                .query_one(
                    "SELECT count(*), count(*) FILTER (WHERE confirmed_at_ms IS NOT NULL) \
                     FROM accounts.identity_deletion_claim",
                    &[],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        };
        harness.service.run_retention_pass().await;
        assert_eq!(
            state().await,
            (1, 0),
            "within the lease nothing is repeated"
        );
        harness
            .clock
            .advance_ms(df_customer::IDENTITY_CLAIM_LEASE_MS);
        harness.service.run_retention_pass().await;
        assert_eq!(state().await, (1, 1), "the repeated deletion is confirmed");
        fixture.finish().await;
    });
}

#[test]
fn a_start_is_refused_while_a_session_carries_any_other_release_name() {
    use TimeoutPolicy as Policy;
    runtime().block_on(async {
        let Some(config) = admin_config() else {
            return;
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let database = format!("df_rollback_check_{nanos}_{}", std::process::id());
        let server = admin(&config).await;
        server
            .batch_execute(&format!("CREATE DATABASE {database}"))
            .await
            .unwrap();
        server
            .batch_execute(&format!(
                "ALTER DATABASE {database} SET transaction_timeout = '10s'"
            ))
            .await
            .unwrap();
        let mut scratch = config.clone();
        scratch.dbname(&database);
        let transport = PostgresTransport::PlaintextLoopbackOnly;
        // A rolled-back binary of an earlier fence level, connected under its own name, and later
        // a session with no name at all.
        let mut older = scratch.clone();
        older.application_name("df-fence-1");
        let rolled_back = admin(&older).await;
        for _ in 0..2 {
            let refused = PostgresAccountStore::open(
                scratch.clone(),
                transport.clone(),
                2,
                Policy::AtMostMs(10_000),
            )
            .await;
            assert!(matches!(
                refused,
                Err(super::AccountStoreOpenError::PreviousReleaseRunning)
            ));
            assert!(
                super::previous_release_running(&scratch, &transport)
                    .await
                    .unwrap()
            );
            let schema: bool = rolled_back
                .query_one("SELECT to_regnamespace('accounts') IS NOT NULL", &[])
                .await
                .unwrap()
                .get(0);
            assert!(!schema, "a refused start migrates nothing");
            if !rolled_back.is_closed() {
                // The second round: the named session ends, an unnamed one takes its place.
                break;
            }
        }
        drop(rolled_back);
        let unnamed = admin(&scratch).await;
        assert!(
            super::previous_release_running(&scratch, &transport)
                .await
                .unwrap()
        );
        drop(unnamed);
        let store =
            PostgresAccountStore::open(scratch.clone(), transport, 2, Policy::AtMostMs(10_000))
                .await
                .expect("only this release's sessions remain");
        drop(store);
        server
            .batch_execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    });
}
