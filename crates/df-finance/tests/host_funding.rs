#![cfg(not(target_arch = "wasm32"))]

mod support;

use tokio_postgres::{Client, NoTls};

use df_commerce::finance_ids::{CampaignKey, OperationKey, PayerId, PriceVersionId, SessionKey};
use df_finance::{
    fakes::{FakeClock, FakeFence, FakeMedia, FakeMembers, SeededIds},
    host_funding::{self as funding, ConsentCommand, Error},
    service::{FinanceConfig, FinanceService, PurchaseCommand},
};

const HOUR: u64 = 3_000_000;

/// The fixture instant: the wall clock read once per test process, so the service clock stays
/// inside the ledger's one-minute tolerance of the database clock whatever month the suite runs in.
fn now() -> i64 {
    static START: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *START.get_or_init(support::attack::now_ms)
}

const SESSION: SessionKey = SessionKey::from_array([0x31; 16]);
const CAMPAIGN: CampaignKey = CampaignKey::from_array([0x32; 16]);
const HOST: PayerId = PayerId::from_array([0x33; 16]);

struct Fixture {
    admin: Client,
    client: Client,
    funding: funding::HostFunding,
    database: String,
    drivers: Vec<tokio::task::JoinHandle<()>>,
}

async fn connect(database: &str) -> (Client, tokio::task::JoinHandle<()>) {
    let (client, connection) = tokio_postgres::connect(
        &format!("host=127.0.0.1 port=55911 user=postgres dbname={database}"),
        NoTls,
    )
    .await
    .unwrap();
    let driver = tokio::spawn(async move {
        connection.await.unwrap();
    });
    (client, driver)
}

impl Fixture {
    async fn new(credit: u64) -> Self {
        let (admin, admin_driver) = connect("postgres").await;
        let database = format!(
            "fundingwire_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        admin
            .batch_execute(&format!("CREATE DATABASE {database}"))
            .await
            .unwrap();
        let (client, driver) = connect(&database).await;
        admin
            .execute("SELECT pg_advisory_lock(7000021)", &[])
            .await
            .unwrap();
        for (_, migration) in support::MIGRATIONS {
            client.batch_execute(migration).await.unwrap();
        }
        admin
            .execute("SELECT pg_advisory_unlock(7000021)", &[])
            .await
            .unwrap();
        // External owners are local fixtures; the finance schema, posting boundary and roles
        // are real.
        client
            .batch_execute(
                "CREATE SCHEMA accounts; \
                 CREATE TABLE accounts.account (account_id bytea PRIMARY KEY, status text); \
                 CREATE SCHEMA campaigns; \
                 CREATE TABLE campaigns.campaign (campaign_id bytea PRIMARY KEY, tenant_id bytea, \
                     status text, spend_preset text, custom_hourly_micro_dollars bigint); \
                 CREATE TABLE campaigns.campaign_member (campaign_id bytea, account_id bytea, \
                     role text, status text); \
                 CREATE SCHEMA df_runtime; \
                 CREATE TABLE df_runtime.table_sessions (session_id bytea PRIMARY KEY, \
                     campaign_id bytea, tenant_id bytea, phase text, ended_at timestamptz);",
            )
            .await
            .unwrap();
        client
            .batch_execute(
                "ALTER TABLE df_runtime.table_sessions ENABLE ROW LEVEL SECURITY; \
                 ALTER TABLE df_runtime.table_sessions FORCE ROW LEVEL SECURITY; \
                 CREATE POLICY finance_session_read ON df_runtime.table_sessions \
                     FOR SELECT TO df_finance USING (true)",
            )
            .await
            .unwrap();
        client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0031_host_funding.sql"
            ))
            .await
            .unwrap();
        // Migration 0059 moves the cancellation function into finance (the rest of that file
        // concerns schemas this fixture does not create).
        client
            .batch_execute(
                "ALTER FUNCTION df_runtime.cancel_host_lobby(bytea,bytea) SET SCHEMA finance",
            )
            .await
            .unwrap();
        client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0062_host_lock_order_and_table_state.sql"
            ))
            .await
            .unwrap();
        client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0066_host_funding_context_pinned.sql"
            ))
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO accounts.account VALUES ($1,'active')",
                &[&HOST.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO campaigns.campaign VALUES ($1,$1,'active','story',NULL)",
                &[&CAMPAIGN.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO campaigns.campaign_member VALUES ($1,$2,'host','active')",
                &[&CAMPAIGN.as_bytes().as_slice(), &HOST.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO df_runtime.table_sessions (session_id,campaign_id,tenant_id,phase) \
                 VALUES ($1,$2,$2,'lobby')",
                &[
                    &SESSION.as_bytes().as_slice(),
                    &CAMPAIGN.as_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        let (posting, posting_driver) = connect(&database).await;
        posting.batch_execute("SET ROLE df_finance").await.unwrap();
        let mut service = FinanceService::new(
            posting,
            FakeFence::new(df_finance::ports::FenceVerdict::Current),
            FakeMedia::new(df_finance::ports::MediaVerdict::Admitted),
            FakeMembers::new(vec![HOST]),
            Box::new(FakeClock::new(now())),
            Box::new(SeededIds::new(90)),
            FinanceConfig::default(),
        );
        let mut version = support::world::price_version();
        version.proposed_pilot = false;
        version.id = PriceVersionId::from_array([0x70; 16]);
        service
            .publish_host_price_version(
                &version,
                funding::HostPrices {
                    story_micro_dollars: HOUR,
                    immersive_micro_dollars: 2 * HOUR,
                    cinematic_micro_dollars: 3 * HOUR,
                },
            )
            .await
            .unwrap();
        service
            .apply_purchase(PurchaseCommand {
                payer: HOST,
                processor: "fake",
                payment_ref: "host-credit",
                currency: df_commerce::ledger::CurrencyTag::USD,
                amount_micro_dollars: credit,
            })
            .await
            .unwrap();
        drop(service);
        client
            .batch_execute(
                "SET ROLE df_finance; SET statement_timeout='10s'; SET lock_timeout='2s'",
            )
            .await
            .unwrap();
        let (funding_client, funding_driver) = connect(&database).await;
        funding_client
            .batch_execute(
                "SET ROLE df_finance; SET statement_timeout='10s'; SET lock_timeout='2s'",
            )
            .await
            .unwrap();
        Self {
            admin,
            client,
            funding: funding::HostFunding::new(funding_client),
            database,
            drivers: vec![admin_driver, driver, posting_driver, funding_driver],
        }
    }

    async fn service(
        &mut self,
        seed: u64,
        now: i64,
    ) -> FinanceService<FakeFence, FakeMedia, FakeMembers> {
        let (client, driver) = connect(&self.database).await;
        self.drivers.push(driver);
        client
            .batch_execute(
                "SET ROLE df_finance; SET statement_timeout='10s'; SET lock_timeout='2s'",
            )
            .await
            .unwrap();
        FinanceService::new(
            client,
            FakeFence::new(df_finance::ports::FenceVerdict::Current),
            FakeMedia::new(df_finance::ports::MediaVerdict::Admitted),
            FakeMembers::new(vec![HOST]),
            Box::new(FakeClock::new(now)),
            Box::new(SeededIds::new(seed)),
            FinanceConfig::default(),
        )
    }

    async fn finish(self) {
        drop(self.client);
        let mut drivers = self.drivers.into_iter();
        let admin_driver = drivers.next();
        for driver in drivers {
            driver.abort();
            let _cancelled = driver.await;
        }
        self.admin
            .batch_execute(&format!("DROP DATABASE {}", self.database))
            .await
            .unwrap();
        drop(self.admin);
        if let Some(driver) = admin_driver {
            driver.abort();
            let _cancelled = driver.await;
        }
    }

    async fn consent(&mut self) {
        self.funding.record_consent(command(), now()).await.unwrap();
    }

    async fn available(&self) -> i64 {
        self.client
            .query_one(
                "SELECT coalesce(sum(b.natural_micro_dollars),0)::bigint \
            FROM finance.account_balance b JOIN finance.account_key k USING(key_id) \
            WHERE k.payer_account_id=$1 AND k.code IN (2110,2210)",
                &[&HOST.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0)
    }
}

fn command() -> ConsentCommand {
    ConsentCommand {
        session: SESSION,
        account: HOST,
        operation: OperationKey::from_array([0x44; 16]),
        price_version: PriceVersionId::from_array([0x70; 16]),
        hourly_micro_dollars: HOUR,
        cap_micro_dollars: HOUR,
        terms_version: 1,
    }
}

#[test]
fn fundinghook_consent_opens_once_and_cancel_returns_the_allocation() {
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        assert!(
            !fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now())
                .await
                .unwrap()
        );
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now()).await,
            Err(Error::ConsentRequired)
        ));
        fixture.consent().await;
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now())
                .await
                .unwrap()
        );
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now() + 1)
            .await
            .unwrap();
        assert_eq!(fixture.available().await, i64::try_from(HOUR).unwrap());
        let allocations: i64 = fixture
            .client
            .query_one("SELECT count(*) FROM finance.allocation", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(allocations, 1);
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now())
                .await
                .unwrap()
        );
        fixture.funding.close(SESSION, now() + 2).await.unwrap();
        fixture.funding.close(SESSION, now() + 3).await.unwrap();
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now() + 4).await,
            Err(Error::Closed)
        ));
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_insufficient_credit_never_partially_opens() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR - 1).await;
        fixture.consent().await;
        assert!(
            !fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now())
                .await
                .unwrap()
        );
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now()).await,
            Err(Error::InsufficientCredit)
        ));
        let count: i64 = fixture
            .client
            .query_one("SELECT count(*) FROM finance.session_funding", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(count, 0);
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_restricted_account_and_stale_price_refuse_consent() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        let mut stale = command();
        stale.price_version = PriceVersionId::from_array([0x71; 16]);
        assert!(matches!(
            fixture.funding.record_consent(stale, now()).await,
            Err(Error::StalePriceVersion)
        ));
        fixture
            .client
            .batch_execute(
                "RESET ROLE; SET session_replication_role=replica; \
                 UPDATE finance.payer SET standing='restricted'; \
                 SET session_replication_role=origin; SET ROLE df_finance",
            )
            .await
            .unwrap();
        assert!(matches!(
            fixture.funding.record_consent(command(), now()).await,
            Err(Error::RestrictedAccount)
        ));
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now()).await,
            Err(Error::RestrictedAccount)
        ));
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_consent_for_a_rate_other_than_the_current_one_is_refused() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        let mut shown = command();
        shown.hourly_micro_dollars = HOUR - 1;
        assert!(matches!(
            fixture.funding.record_consent(shown, now()).await,
            Err(Error::StalePriceVersion)
        ));
        let consents: i64 = fixture
            .client
            .query_one("SELECT count(*) FROM finance.host_session_consent", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(consents, 0);
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_a_price_published_after_the_allocation_never_strands_the_lobby() {
    support::run(async {
        let mut fixture = Fixture::new(4 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        let mut service = fixture.service(92, now() + 1).await;
        let mut version = support::world::price_version();
        version.proposed_pilot = false;
        version.id = PriceVersionId::from_array([0x72; 16]);
        version.label = "host-after-allocation".into();
        service
            .publish_host_price_version(
                &version,
                funding::HostPrices {
                    story_micro_dollars: 2 * HOUR,
                    immersive_micro_dollars: 2 * HOUR,
                    cinematic_micro_dollars: 3 * HOUR,
                },
            )
            .await
            .unwrap();
        // The allocation made at the old price is still held and still starts the table, and the
        // quote shown is exactly the price version, rate and limit finance enforces for it.
        let shown = fixture
            .funding
            .quote(SESSION, HOST, now() + 2)
            .await
            .unwrap();
        assert_eq!(shown.price_version, PriceVersionId::from_array([0x70; 16]));
        assert_eq!(
            (shown.hourly_micro_dollars, shown.cap_micro_dollars),
            (HOUR, HOUR)
        );
        let enforced: (i64, i64) = {
            let row = fixture
                .client
                .query_one(
                    "SELECT hourly_ceiling_micro_dollars, session_ceiling_micro_dollars \
                     FROM finance.session_funding",
                    &[],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        };
        assert_eq!(
            enforced,
            (
                i64::try_from(shown.hourly_micro_dollars).unwrap(),
                i64::try_from(shown.cap_micro_dollars).unwrap()
            )
        );
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now() + 2)
                .await
                .unwrap()
        );
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now() + 3)
            .await
            .unwrap();
        // The consent already given is replayed after the newer price published, not refused.
        fixture
            .funding
            .record_consent(command(), now() + 3)
            .await
            .unwrap();
        // A consent for the newly published price is stale: the lobby is funded at the old one.
        let mut consent = command();
        consent.operation = OperationKey::from_array([0x46; 16]);
        consent.price_version = version.id;
        consent.hourly_micro_dollars = 2 * HOUR;
        consent.cap_micro_dollars = 2 * HOUR;
        assert!(matches!(
            fixture.funding.record_consent(consent, now() + 4).await,
            Err(Error::StalePriceVersion)
        ));
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now() + 5)
                .await
                .unwrap()
        );
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_nonhost_cannot_consent_and_replay_keeps_original_date() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        let mut foreign = command();
        foreign.account = PayerId::from_array([0x55; 16]);
        assert!(matches!(
            fixture.funding.record_consent(foreign, now()).await,
            Err(Error::NotHost)
        ));
        fixture.consent().await;
        let mut changed = command();
        changed.cap_micro_dollars = 2 * HOUR;
        assert!(matches!(
            fixture.funding.record_consent(changed, now() + 1).await,
            Err(Error::InvalidConsent)
        ));
        fixture
            .funding
            .record_consent(command(), now() + 1)
            .await
            .unwrap();
        assert_eq!(
            fixture
                .funding
                .quote(SESSION, HOST, now() + 2)
                .await
                .unwrap()
                .consented_at_ms,
            Some(now())
        );
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_a_new_price_requires_new_consent_and_cancellation_before_start_is_final() {
    support::run(async {
        let mut fixture = Fixture::new(4 * HOUR).await;
        fixture.consent().await;
        let mut service = fixture.service(91, now() + 1).await;
        let mut version = support::world::price_version();
        version.proposed_pilot = false;
        version.id = PriceVersionId::from_array([0x71; 16]);
        version.label = "host-new-price".into();
        service
            .publish_host_price_version(
                &version,
                funding::HostPrices {
                    story_micro_dollars: 2 * HOUR,
                    immersive_micro_dollars: 2 * HOUR,
                    cinematic_micro_dollars: 3 * HOUR,
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now() + 2).await,
            Err(Error::StalePriceVersion)
        ));
        let mut consent = command();
        consent.operation = OperationKey::from_array([0x45; 16]);
        consent.price_version = version.id;
        consent.hourly_micro_dollars = 2 * HOUR;
        consent.cap_micro_dollars = 2 * HOUR;
        fixture
            .funding
            .record_consent(consent, now() + 3)
            .await
            .unwrap();
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now() + 4)
                .await
                .unwrap()
        );
        fixture.funding.close(SESSION, now() + 5).await.unwrap();
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now() + 6).await,
            Err(Error::Closed)
        ));
        assert_eq!(fixture.available().await, i64::try_from(4 * HOUR).unwrap());
        drop(service);
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_concurrent_start_replays_allocate_the_first_hour_once() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        fixture.consent().await;
        let (second_client, driver) = connect(&fixture.database).await;
        fixture.drivers.push(driver);
        second_client
            .batch_execute("SET ROLE df_finance")
            .await
            .unwrap();
        let mut second = funding::HostFunding::new(second_client);
        let (first, replayed) = tokio::join!(
            fixture.funding.open(CAMPAIGN, SESSION, now()),
            second.open(CAMPAIGN, SESSION, now())
        );
        first.unwrap();
        replayed.unwrap();
        assert_eq!(fixture.available().await, 0);
        assert!(
            fixture
                .funding
                .start_fundable(CAMPAIGN, SESSION, now())
                .await
                .unwrap()
        );
        drop(second);
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_close_preserves_reserved_credit_until_the_attempt_has_a_known_outcome() {
    support::run(async {
        use df_commerce::finance_ids::{AttemptId, EffectId, TenantKey};
        let mut fixture = Fixture::new(HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        let mut service = fixture.service(92, now() + 1000).await;
        let command = df_finance::admit::AdmitCommand {
            operation: OperationKey::from_array([0x46; 16]),
            attempt: AttemptId::from_array([0x47; 16]),
            effect: EffectId::from_array([0x48; 16]),
            fence: df_finance::ports::FenceRequest {
                tenant: TenantKey::from_array(*CAMPAIGN.as_bytes()),
                campaign: CAMPAIGN,
                recovery_epoch: 1,
                claim_seq: 1,
                placement_id: [0x49; 16],
            },
            session: SESSION,
            route: support::world::route(),
            work_class: df_commerce::admission::WorkClass::Essential,
            maximum_units: vec![("text_input".into(), 1000), ("text_output".into(), 1000)],
            estimate_units: vec![("text_input".into(), 1000), ("text_output".into(), 1000)],
            quote: None,
            request_digest: [0x50; 32],
            media: None,
        };
        service.admit(&command).await.unwrap();
        let deadlines = df_commerce::lifecycle::Deadlines::default();
        service
            .prepare_dispatch(command.attempt, deadlines)
            .await
            .unwrap();
        service
            .mark_attempt_sent(command.attempt, [0x51; 16], deadlines)
            .await
            .unwrap();
        fixture.funding.close(SESSION, now() + 2000).await.unwrap();
        let status: String = fixture
            .client
            .query_one("SELECT status FROM finance.session_funding", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(status, "settling");
        let held: i64 = fixture
            .client
            .query_one(
                "SELECT coalesce(sum(natural_micro_dollars),0)::bigint \
                 FROM finance.account_balance JOIN finance.account_key USING(key_id) \
                 WHERE code IN (2130,2230)",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert!(held > 0);
        assert_eq!(
            fixture.available().await + held,
            i64::try_from(HOUR).unwrap()
        );
        fixture.funding.close(SESSION, now() + 3000).await.unwrap();
        assert_eq!(
            fixture.available().await + held,
            i64::try_from(HOUR).unwrap()
        );
        drop(service);
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_the_posting_boundary_refuses_reopening_through_a_closure_event() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        fixture.funding.close(SESSION, now() + 1).await.unwrap();
        let tx = fixture.client.transaction().await.unwrap();
        let lock = serde_json::json!({"payer":HOST.hex(),"session":SESSION.hex()}).to_string();
        tx.query_one(
            "SELECT finance.lock_flow('allocate',$1::text::jsonb)",
            &[&lock],
        )
        .await
        .unwrap();
        let revision: i64 = tx
            .query_one(
                "SELECT revision FROM finance.session_funding WHERE session_id=$1",
                &[&SESSION.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        let event =
            serde_json::json!({"event_id":"99".repeat(16),"event_kind":"host_funding_closed",
            "payload_schema":1,"entries":[],"changes":[{"kind":"host_session_close_update",
            "expected_revision":revision,"row":{"session_id":format!(r"\x{}",SESSION.hex()),
                "status":"open","settling_at_ms":now()+1,"closed_at_ms":null}}]})
            .to_string();
        let error = tx
            .query_one("SELECT finance.commit_event($1::text::jsonb)", &[&event])
            .await
            .unwrap_err();
        assert_eq!(error.code().map(|code| code.code()), Some("FN003"));
        tx.rollback().await.unwrap();
        fixture.finish().await;
    });
}

#[test]
fn a_proposed_pilot_price_version_admits_no_new_funding() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        assert!(fixture.funding.quote(SESSION, HOST, now()).await.is_ok());
        let mut version = support::world::price_version();
        version.proposed_pilot = true;
        version.id = PriceVersionId::from_array([0x78; 16]);
        version.label = "proposed-pilot-prices".to_owned();
        version.tariff.clear();
        let prices = funding::HostPrices {
            story_micro_dollars: 3_000_000,
            immersive_micro_dollars: 8_000_000,
            cinematic_micro_dollars: 20_000_000,
        };
        funding::publish_host_price_version(&mut fixture.client, &version, prices, now())
            .await
            .unwrap();
        let credit_before = fixture.available().await;
        let refused = fixture.funding.quote(SESSION, HOST, now()).await;
        assert!(matches!(refused, Err(funding::Error::PriceUnavailable)));
        // Admission end to end: consenting (which opens the funding) is refused and nothing is
        // written.
        let consent = fixture.funding.record_consent(command(), now()).await;
        assert!(matches!(consent, Err(funding::Error::PriceUnavailable)));
        let opened = fixture.funding.open(CAMPAIGN, SESSION, now()).await;
        assert!(matches!(opened, Err(funding::Error::PriceUnavailable)));
        let written: i64 = fixture
            .client
            .query_one(
                "SELECT (SELECT count(*) FROM finance.host_session_consent) \
                 + (SELECT count(*) FROM finance.session_funding)",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(written, 0);
        assert_eq!(fixture.available().await, credit_before);
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_published_customer_prices_replay_and_refuse_changed_version_payload() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        let mut version = support::world::price_version();
        version.proposed_pilot = false;
        version.id = PriceVersionId::from_array([0x77; 16]);
        version.label = "fundingwire-published-prices".to_owned();
        version.tariff.clear();
        let prices = funding::HostPrices {
            story_micro_dollars: 3_000_000,
            immersive_micro_dollars: 8_000_000,
            cinematic_micro_dollars: 20_000_000,
        };
        funding::publish_host_price_version(&mut fixture.client, &version, prices, now() + 100)
            .await
            .unwrap();
        funding::publish_host_price_version(&mut fixture.client, &version, prices, now() + 100)
            .await
            .unwrap();
        let row = fixture
            .client
            .query_one(
                "SELECT effective_from_ms, presets::text FROM finance.price_version \
                 WHERE price_version_id=$1",
                &[&version.id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), now() + 100);
        assert_eq!(
            fixture
                .funding
                .quote(SESSION, HOST, now())
                .await
                .unwrap()
                .price_version,
            PriceVersionId::from_array([0x70; 16])
        );
        assert_eq!(
            fixture
                .funding
                .quote(SESSION, HOST, now() + 100)
                .await
                .unwrap()
                .price_version,
            version.id
        );

        let presets: serde_json::Value = serde_json::from_str(&row.get::<_, String>(1)).unwrap();
        assert_eq!(presets["story"]["hourly_ceiling_micro_dollars"], 3_000_000);
        assert_eq!(
            presets["immersive"]["hourly_ceiling_micro_dollars"],
            8_000_000
        );
        assert_eq!(
            presets["cinematic"]["hourly_ceiling_micro_dollars"],
            20_000_000
        );
        let changed = funding::HostPrices {
            story_micro_dollars: 3_000_001,
            ..prices
        };
        assert!(
            funding::publish_host_price_version(
                &mut fixture.client,
                &version,
                changed,
                now() + 100
            )
            .await
            .is_err()
        );
        assert!(
            funding::publish_host_price_version(&mut fixture.client, &version, prices, now() + 101)
                .await
                .is_err()
        );
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_durable_cancel_before_start_releases_credit_and_can_finish_after_restart() {
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        assert_eq!(fixture.available().await, i64::try_from(HOUR).unwrap());
        for account in [PayerId::from_array([0x98; 16]), HOST] {
            let cancelled = fixture
                .client
                .query_one(
                    "SELECT finance.cancel_host_lobby($1,$2)",
                    &[
                        &SESSION.as_bytes().as_slice(),
                        &account.as_bytes().as_slice(),
                    ],
                )
                .await
                .unwrap()
                .get::<_, bool>(0);
            assert_eq!(cancelled, account == HOST);
        }
        // The lifecycle commit survives independently of the later finance transaction.
        let mut reopened = fixture.service(234, now() + 200).await;
        reopened.close_host_session(SESSION).await.unwrap();
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        reopened.close_host_session(SESSION).await.unwrap();
        assert!(
            fixture
                .client
                .query_one(
                    "SELECT finance.cancel_host_lobby($1,$2)",
                    &[&SESSION.as_bytes().as_slice(), &HOST.as_bytes().as_slice()]
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        assert!(matches!(
            fixture.funding.open(CAMPAIGN, SESSION, now() + 201).await,
            Err(Error::Closed)
        ));
        drop(reopened);
        fixture.finish().await;
    });
}

async fn session_phase(admin: &tokio_postgres::Client) -> String {
    admin
        .query_one(
            "SELECT phase FROM df_runtime.table_sessions WHERE session_id = $1",
            &[&SESSION.as_bytes().as_slice()],
        )
        .await
        .unwrap()
        .get(0)
}

#[test]
fn fundingwire_cancel_lobby_ends_the_session_and_releases_credit_in_one_transaction() {
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        assert_eq!(fixture.available().await, i64::try_from(HOUR).unwrap());
        // Not the host: refused, and neither the session nor the credit moved.
        let mut service = fixture.service(301, now() + 1).await;
        assert!(matches!(
            service
                .cancel_host_lobby(SESSION, PayerId::from_array([0x98; 16]))
                .await,
            Err(Error::NotHost)
        ));
        assert_eq!(fixture.available().await, i64::try_from(HOUR).unwrap());
        let (admin, driver) = connect(&fixture.database).await;
        assert_eq!(session_phase(&admin).await, "lobby");
        // The host: the session ends and the credit returns together; a repeat changes nothing.
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(session_phase(&admin).await, "ended");
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        drop(admin);
        driver.abort();
        let _ = driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_cancel_tells_a_started_session_from_one_that_ended_on_its_own() {
    support::run(async {
        let mut fixture = Fixture::new(HOUR).await;
        let (admin, driver) = connect(&fixture.database).await;
        let mut service = fixture.service(303, now() + 1).await;
        admin
            .batch_execute("UPDATE df_runtime.table_sessions SET phase='preparing'")
            .await
            .unwrap();
        assert!(matches!(
            service.cancel_host_lobby(SESSION, HOST).await,
            Err(Error::NotInLobby)
        ));
        admin
            .batch_execute("UPDATE df_runtime.table_sessions SET phase='ended'")
            .await
            .unwrap();
        assert!(matches!(
            service.cancel_host_lobby(SESSION, HOST).await,
            Err(Error::Closed)
        ));
        assert!(matches!(
            service
                .cancel_host_lobby(SESSION, PayerId::from_array([0x98; 16]))
                .await,
            Err(Error::NotHost)
        ));
        drop(admin);
        driver.abort();
        let _ = driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_cancel_refuses_started_sessions() {
    support::run(async {
        let fixture = Fixture::new(HOUR).await;
        let (admin, driver) = connect(&fixture.database).await;
        admin
            .batch_execute("UPDATE df_runtime.table_sessions SET phase='preparing'")
            .await
            .unwrap();
        assert!(
            !fixture
                .client
                .query_one(
                    "SELECT finance.cancel_host_lobby($1,$2)",
                    &[&SESSION.as_bytes().as_slice(), &HOST.as_bytes().as_slice()]
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        drop(admin);
        driver.abort();
        let _ = driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_force_rls_definer_policies_are_required_for_quote_and_cancel() {
    support::run(async {
        let fixture = Fixture::new(HOUR).await;
        let (admin, driver) = connect(&fixture.database).await;
        admin
            .batch_execute(
                "DROP POLICY finance_host_funding_read ON df_runtime.table_sessions; \
                 DROP POLICY finance_host_lobby_end ON df_runtime.table_sessions",
            )
            .await
            .unwrap();
        assert!(matches!(
            fixture.funding.quote(SESSION, HOST, now()).await,
            Err(Error::NotHost)
        ));
        admin
            .batch_execute(
                "CREATE POLICY finance_host_funding_read ON df_runtime.table_sessions \
                 FOR SELECT TO df_finance_definer USING (true)",
            )
            .await
            .unwrap();
        assert_eq!(
            fixture
                .funding
                .quote(SESSION, HOST, now())
                .await
                .unwrap()
                .hourly_micro_dollars,
            HOUR
        );
        assert!(
            !fixture
                .client
                .query_one(
                    "SELECT finance.cancel_host_lobby($1,$2)",
                    &[&SESSION.as_bytes().as_slice(), &HOST.as_bytes().as_slice()]
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        admin
            .batch_execute(
                "CREATE POLICY finance_host_lobby_end ON df_runtime.table_sessions \
                 FOR UPDATE TO df_finance_definer USING (phase IN ('lobby','ended')) \
                 WITH CHECK (phase='ended')",
            )
            .await
            .unwrap();
        assert!(
            fixture
                .client
                .query_one(
                    "SELECT finance.cancel_host_lobby($1,$2)",
                    &[&SESSION.as_bytes().as_slice(), &HOST.as_bytes().as_slice()]
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        drop(admin);
        driver.abort();
        let _ = driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_cancel_lobby_rolls_back_the_session_end_when_the_release_fails() {
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        let (admin, driver) = connect(&fixture.database).await;
        let count = async |sql: &str| -> i64 { admin.query_one(sql, &[]).await.unwrap().get(0) };
        // The release refuses a funded session whose consent record is gone (`not host funding`,
        // FH003), which happens after the session row was updated inside the same transaction.
        admin
            .batch_execute(
                "CREATE TABLE finance.consent_backup AS \
                 SELECT * FROM finance.host_session_consent; \
                 ALTER TABLE finance.host_session_consent DISABLE TRIGGER USER; \
                 DELETE FROM finance.host_session_consent",
            )
            .await
            .unwrap();
        let mut service = fixture.service(302, now() + 1).await;
        let failure = service.cancel_host_lobby(SESSION, HOST).await;
        assert!(
            matches!(&failure, Err(Error::Finance(error)) if error.sqlstate() == Some("FH003")),
            "{failure:?}"
        );
        // Nothing moved: the session is still a lobby, no cancellation or finance-close marker was
        // written, and the allocation is still active with its credit held.
        assert_eq!(session_phase(&admin).await, "lobby");
        assert_eq!(
            count("SELECT count(*) FROM df_runtime.host_lobby_cancel").await,
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM finance.host_session_close").await,
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM finance.allocation WHERE status = 'active'").await,
            1
        );
        assert_eq!(fixture.available().await, i64::try_from(HOUR).unwrap());
        // Restoring the record lets the same cancellation succeed, and a repeat changes nothing.
        admin
            .batch_execute(
                "INSERT INTO finance.host_session_consent SELECT * FROM finance.consent_backup; \
                 ALTER TABLE finance.host_session_consent ENABLE TRIGGER USER; \
                 DROP TABLE finance.consent_backup",
            )
            .await
            .unwrap();
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(session_phase(&admin).await, "ended");
        assert_eq!(
            count("SELECT count(*) FROM df_runtime.host_lobby_cancel").await,
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM finance.host_session_close").await,
            1
        );
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(fixture.available().await, i64::try_from(2 * HOUR).unwrap());
        drop(admin);
        driver.abort();
        let _ = driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_cancel_releases_a_contributors_allocation_as_well_as_the_hosts() {
    use df_finance::customer_reads::{AllocateError, AllocateOutcome};
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        let (admin, admin_driver) = connect(&fixture.database).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        // A player who is not the host puts their own credit into the table.
        let contributor = PayerId::from_array([0x34; 16]);
        admin
            .execute(
                "INSERT INTO accounts.account VALUES ($1,'active')",
                &[&contributor.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO campaigns.campaign_member VALUES ($1,$2,'player','active')",
                &[
                    &CAMPAIGN.as_bytes().as_slice(),
                    &contributor.as_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        let mut service = fixture.service(401, now() + 1).await;
        service
            .apply_purchase(PurchaseCommand {
                payer: contributor,
                processor: "fake",
                payment_ref: "contributor-credit",
                currency: df_commerce::ledger::CurrencyTag::USD,
                amount_micro_dollars: HOUR,
            })
            .await
            .unwrap();
        assert_eq!(
            service
                .allocate_at_session_policy(
                    contributor,
                    SESSION,
                    OperationKey::from_array([0x45; 16]),
                    HOUR
                )
                .await,
            Ok::<_, AllocateError>(AllocateOutcome::Applied)
        );
        let available = |payer: PayerId| {
            let admin = &admin;
            async move {
                admin
                    .query_one(
                        "SELECT coalesce(sum(b.natural_micro_dollars),0)::bigint \
                         FROM finance.account_balance b JOIN finance.account_key k USING(key_id) \
                         WHERE k.payer_account_id=$1 AND k.code IN (2110,2210)",
                        &[&payer.as_bytes().as_slice()],
                    )
                    .await
                    .unwrap()
                    .get::<_, i64>(0)
            }
        };
        assert_eq!(available(contributor).await, 0);
        // The host cancels the lobby: both people get their credit back in the same close.
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(
            available(contributor).await,
            i64::try_from(HOUR).unwrap(),
            "the contributor's credit is not left allocated to an ended table"
        );
        assert_eq!(available(HOST).await, i64::try_from(2 * HOUR).unwrap());
        let allocated: i64 = admin
            .query_one(
                "SELECT coalesce(sum(b.natural_micro_dollars),0)::bigint \
                 FROM finance.account_balance b JOIN finance.account_key k USING(key_id) \
                 WHERE k.code IN (2120,2220)",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(allocated, 0);
        // A repeat of the cancellation changes nothing.
        service.cancel_host_lobby(SESSION, HOST).await.unwrap();
        assert_eq!(available(contributor).await, i64::try_from(HOUR).unwrap());
        admin_driver.abort();
        let _ = admin_driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_cancel_and_a_contributors_allocate_never_wait_on_each_other() {
    use df_finance::customer_reads::{AllocateError, AllocateOutcome};
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        let (admin, admin_driver) = connect(&fixture.database).await;
        let contributor = PayerId::from_array([0x35; 16]);
        admin
            .execute(
                "INSERT INTO accounts.account VALUES ($1,'active')",
                &[&contributor.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        admin
            .execute(
                "INSERT INTO campaigns.campaign_member VALUES ($1,$2,'player','active')",
                &[
                    &CAMPAIGN.as_bytes().as_slice(),
                    &contributor.as_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        let mut service = fixture.service(501, now() + 1).await;
        service
            .apply_purchase(PurchaseCommand {
                payer: contributor,
                processor: "fake",
                payment_ref: "contributor-credit-2",
                currency: df_commerce::ledger::CurrencyTag::USD,
                amount_micro_dollars: HOUR,
            })
            .await
            .unwrap();
        assert_eq!(
            service
                .allocate_at_session_policy(
                    contributor,
                    SESSION,
                    OperationKey::from_array([0x46; 16]),
                    HOUR
                )
                .await,
            Ok::<_, AllocateError>(AllocateOutcome::Applied)
        );
        // An allocation of the contributor's is part-way through: it holds the payer's row and has
        // not yet asked for the table's funding row. The close starts now.
        let (holder, holder_driver) = connect(&fixture.database).await;
        holder.batch_execute("BEGIN").await.unwrap();
        holder
            .query(
                "SELECT account_id FROM finance.payer WHERE account_id = $1 FOR UPDATE",
                &[&contributor.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let cancel = tokio::spawn(async move { service.cancel_host_lobby(SESSION, HOST).await });
        let mut waiting = 0_i64;
        for _ in 0..200 {
            waiting = admin
                .query_one(
                    "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
                     WHERE NOT l.granted AND a.datname = current_database()",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            if waiting > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(waiting > 0, "the close waits for the payer's row");
        // The allocation goes on to the funding row: the close holds no lock the allocation
        // needs, so this neither waits nor is chosen as a deadlock victim.
        holder
            .query(
                "SELECT session_id FROM finance.session_funding WHERE session_id = $1 FOR UPDATE",
                &[&SESSION.as_bytes().as_slice()],
            )
            .await
            .expect("no deadlock with the close");
        holder.batch_execute("COMMIT").await.unwrap();
        cancel.await.unwrap().expect("the close completes");
        let returned: i64 = admin
            .query_one(
                "SELECT coalesce(sum(b.natural_micro_dollars),0)::bigint \
                 FROM finance.account_balance b JOIN finance.account_key k USING(key_id) \
                 WHERE k.payer_account_id=$1 AND k.code IN (2110,2210)",
                &[&contributor.as_bytes().as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(returned, i64::try_from(HOUR).unwrap());
        for driver in [admin_driver, holder_driver] {
            driver.abort();
            let _ = driver.await;
        }
        fixture.finish().await;
    });
}

#[test]
fn fundingwire_opening_records_the_pace_and_a_later_campaign_change_does_not_relabel_it() {
    use df_finance::customer_reads::PinnedPace;
    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        fixture.consent().await;
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now())
            .await
            .unwrap();
        let (admin, admin_driver) = connect(&fixture.database).await;
        let recorded: String = admin
            .query_one("SELECT pace FROM finance.session_pace", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(recorded, "story");
        // The host then makes the campaign's default a custom rate that equals no preset, and
        // another that equals Story's price: the open table stays what it opened as.
        admin
            .batch_execute(&format!(
                "UPDATE campaigns.campaign SET spend_preset = 'custom', \
                 custom_hourly_micro_dollars = {HOUR}"
            ))
            .await
            .unwrap();
        let service = fixture.service(601, now() + 1).await;
        let pots = service.session_pots(&[SESSION], HOST).await.unwrap();
        assert_eq!(pots[0].1.pace, PinnedPace::Story);
        // Opened again, nothing is recorded twice.
        fixture
            .funding
            .open(CAMPAIGN, SESSION, now() + 2)
            .await
            .unwrap();
        let rows: i64 = admin
            .query_one("SELECT count(*) FROM finance.session_pace", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(rows, 1);
        admin_driver.abort();
        let _ = admin_driver.await;
        fixture.finish().await;
    });
}

#[test]
fn fundinghook_refuses_host_consent_cap_above_session_pool_ceiling() {
    use df_commerce::margin::{
        DEFAULT_PILOT_BALANCE_CAP_MICRO_USD, FINCEN_CLOSED_LOOP_MAX_MICRO_USD,
    };

    support::run(async {
        let mut fixture = Fixture::new(2 * HOUR).await;
        let quote = fixture.funding.quote(SESSION, HOST, now()).await.unwrap();

        // Cap $1 above the $500 pilot session-pool ceiling is refused.
        let over_pilot = ConsentCommand {
            session: SESSION,
            account: HOST,
            operation: OperationKey::from_array([0x61; 16]),
            price_version: quote.price_version,
            hourly_micro_dollars: quote.hourly_micro_dollars,
            cap_micro_dollars: DEFAULT_PILOT_BALANCE_CAP_MICRO_USD + 1,
            terms_version: funding::CONSENT_TERMS_VERSION,
        };
        assert!(matches!(
            fixture.funding.record_consent(over_pilot, now()).await,
            Err(Error::InvalidConsent)
        ));

        // Cap above the $1,999 federal FinCEN ceiling is also refused.
        let over_fincen = ConsentCommand {
            operation: OperationKey::from_array([0x62; 16]),
            cap_micro_dollars: FINCEN_CLOSED_LOOP_MAX_MICRO_USD + 1,
            ..over_pilot
        };
        assert!(matches!(
            fixture.funding.record_consent(over_fincen, now()).await,
            Err(Error::InvalidConsent)
        ));

        // Exact $500 pilot cap is accepted.
        let at_pilot = ConsentCommand {
            operation: OperationKey::from_array([0x63; 16]),
            cap_micro_dollars: DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
            ..over_pilot
        };
        fixture
            .funding
            .record_consent(at_pilot, now())
            .await
            .expect("consent at exact pilot ceiling succeeds");
        fixture.finish().await;
    });
}
