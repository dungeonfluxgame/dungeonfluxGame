//! JOURNEY-01 exercises the real HTTP router with scratch PostgreSQL and no provider traffic.

use std::{collections::BTreeMap, net::SocketAddr, path::PathBuf, time::Duration};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
};
use futures::FutureExt;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{Hosted, config::Config, database::Connection};

const ORIGIN: &str = "http://127.0.0.1:8099";
const PASSWORD: &str = "lantern under the old mill";

struct Fixture {
    admin: Connection,
    database: String,
    url: String,
    root: PathBuf,
    /// Whether `config` names the provisioned runtime login (`df_portal_runtime`) for the
    /// service's own connections, the migrator staying the superuser.
    as_runtime_login: std::cell::Cell<bool>,
}

impl Fixture {
    async fn new() -> Self {
        let config = "host=127.0.0.1 port=55911 user=postgres dbname=postgres"
            .parse()
            .unwrap();
        let admin = Connection::open(
            &config,
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let token = df_customer::SecretToken::generate().unwrap();
        let suffix = &token.text()[..16];
        let database = format!("fundingwire_{suffix}");
        admin
            .client
            .batch_execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/tmp/agents/FUNDINGWIRE")
            .join(&database);
        std::fs::create_dir_all(root.join("bundle")).unwrap();
        std::fs::write(
            root.join("bundle/index.html"),
            "<!doctype html><title>Hosted fixture</title>",
        )
        .unwrap();
        crate::runtime::write_adventure_pictures(&root.join("bundle"));
        Self {
            admin,
            url: format!("host=127.0.0.1 port=55911 user=postgres dbname={database}"),
            database,
            root,
            as_runtime_login: std::cell::Cell::new(false),
        }
    }

    fn config(&self) -> Config {
        self.config_in(None)
    }

    /// The configuration, with telemetry kept in `telemetry_dir` when it is given.
    fn config_in(&self, telemetry_dir: Option<&std::path::Path>) -> Config {
        let mut values = BTreeMap::from([
            ("DF_PROFILE", "development".to_owned()),
            ("DF_TRIAL_EMAIL_HMAC_KEY", "33".repeat(32)),
            ("DF_CAMPAIGN_IP_KEY", "11".repeat(32)),
            ("DF_CAMPAIGN_CODE_KEY", "22".repeat(32)),
            ("DF_GAMEPLAY_PUBLIC_URL", ORIGIN.to_owned()),
            ("DF_GAMEPLAY_DATABASE_TLS", "loopback-plaintext".to_owned()),
            (
                "DF_PORTAL_DATABASE_URL",
                if self.as_runtime_login.get() {
                    format!(
                        "host=127.0.0.1 port=55911 user=df_portal_runtime dbname={}",
                        self.database
                    )
                } else {
                    self.url.clone()
                },
            ),
            ("DF_PORTAL_MIGRATOR_DATABASE_URL", self.url.clone()),
            (
                "DF_PORTAL_BUNDLE_DIR",
                self.root.join("bundle").to_string_lossy().into_owned(),
            ),
            (
                "DF_PORTAL_OUTBOX",
                self.root.join("outbox").to_string_lossy().into_owned(),
            ),
        ]);
        values.insert(
            "DF_CUSTOMER_PRICES",
            crate::database::approved_test_catalog()
                .to_string_lossy()
                .into_owned(),
        );
        if let Some(dir) = telemetry_dir {
            values.insert("DF_TELEMETRY_DIR", dir.to_string_lossy().into_owned());
        }
        Config::parse(|key| values.get(key).cloned()).unwrap()
    }

    async fn finish(self) {
        assert!(self.database.starts_with("fundingwire_"));
        assert!(
            self.database
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        );
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let row = self
                    .admin
                    .client
                    .query_one(
                        "SELECT count(*) FROM pg_stat_activity WHERE datname = $1",
                        &[&self.database],
                    )
                    .await
                    .unwrap();
                if row.get::<_, i64>(0) == 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned database connections close before cleanup");
        self.admin
            .client
            .batch_execute(&format!("DROP DATABASE {}", self.database))
            .await
            .unwrap();
        let root = self.root.canonicalize().unwrap();
        let permitted = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/tmp/agents/FUNDINGWIRE")
            .canonicalize()
            .unwrap();
        assert!(root.starts_with(permitted));
        std::fs::remove_dir_all(root).unwrap();
    }

    async fn token(&self) -> String {
        let outbox = df_customer::DevOutbox::open(self.root.join("outbox"))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(entry) = outbox.index().await.unwrap().last() {
                    let mail = outbox.message(entry.sequence).await.unwrap().unwrap();
                    let (_, tail) = mail.split_once("#token=").unwrap();
                    break tail.chars().take_while(char::is_ascii_hexdigit).collect();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
}

#[derive(Clone)]
struct Browser {
    router: Router,
    cookies: BTreeMap<String, String>,
    csrf: String,
    /// Sent as `traceparent` with every request when set.
    traceparent: Option<String>,
}

impl Browser {
    fn new(router: Router) -> Self {
        Self {
            router,
            cookies: BTreeMap::new(),
            csrf: String::new(),
            traceparent: None,
        }
    }

    async fn request(&mut self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("origin", ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .header(
                header::CONTENT_TYPE,
                if path.starts_with("/app/dev/") && method == "POST" {
                    "application/x-www-form-urlencoded"
                } else {
                    "application/json"
                },
            )
            .header("x-df-csrf", &self.csrf)
            .header(
                header::COOKIE,
                self.cookies
                    .iter()
                    .map(|(key, value)| format!("{key}={value}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
            .body(if method == "GET" {
                Body::empty()
            } else {
                Body::from(if path.starts_with("/app/dev/") {
                    format!("csrf={}", self.csrf)
                } else {
                    body.to_string()
                })
            })
            .unwrap();
        if let Some(traceparent) = &self.traceparent {
            request
                .headers_mut()
                .insert("traceparent", traceparent.parse().unwrap());
        }
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 43210))));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let pair = cookie.to_str().unwrap().split(';').next().unwrap();
            let (key, value) = pair.split_once('=').unwrap();
            self.cookies.insert(key.to_owned(), value.to_owned());
        }
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if let Some(csrf) = parsed.get("csrf").and_then(Value::as_str) {
            self.csrf = csrf.to_owned();
        }
        (status, parsed)
    }

    async fn operation(&mut self) -> String {
        let (status, body) = self.request("GET", "/app/api/operation", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        body["operation"].as_str().unwrap().to_owned()
    }

    async fn verified(&mut self, fixture: &Fixture) {
        self.verified_as(fixture, "journey@example.test").await;
    }

    async fn verified_as(&mut self, fixture: &Fixture, email: &str) {
        assert_eq!(
            self.request("GET", "/app/api/session", Value::Null).await.0,
            StatusCode::OK
        );
        let operation = self.operation().await;
        let (status, body) = self
            .request(
                "POST",
                "/app/api/sign-up",
                json!({"email": email, "password": PASSWORD, "is_adult": true,
                    "is_us_resident": true, "accepts_terms": true, "terms_version": "terms-2026-10",
                    "operation": operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let row = connection
            .client
            .query_one(
                "SELECT count(*) FROM accounts.tenant t JOIN accounts.account a \
                 ON a.account_id = t.owner_account_id WHERE a.email_normalized = $1",
                &[&email],
            )
            .await
            .unwrap();
        assert_eq!(
            row.get::<_, i64>(0),
            0,
            "unverified accounts have no tenant"
        );
        drop(connection);
        let token = fixture.token().await;
        let (status, body) = self
            .request(
                "POST",
                "/app/api/verify-email",
                json!({"token":token,"password":PASSWORD,"confirmation":PASSWORD}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            self.request("GET", "/app/api/session", Value::Null).await.0,
            StatusCode::OK
        );
        let (status, body) = self
            .request(
                "POST",
                "/app/api/sign-in",
                json!({"email":email,"password":PASSWORD}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["account"]["is_verified"], true);
    }

    async fn top_up(&mut self) {
        let (status, before) = self.request("GET", "/app/api/overview", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{before}");
        assert_eq!(before["balance"]["purchased_available_micro_dollars"], 0);
        assert_eq!(
            before["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
        let operation = self.operation().await;
        let body = json!({"amount_cents":2000,"operation":operation});
        let (status, checkout) = self
            .request("POST", "/app/api/credit/checkouts", body.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{checkout}");
        assert_eq!(
            self.request("POST", "/app/api/credit/checkouts", body)
                .await
                .1,
            checkout
        );
        let id = checkout["checkout_id"].as_str().unwrap();
        let (status, pending) = self
            .request(
                "GET",
                &format!("/app/api/credit/checkouts/{id}"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pending["status"], "pending");
        assert_eq!(
            self.request("GET", "/app/api/overview", Value::Null)
                .await
                .1["balance"]["purchased_available_micro_dollars"],
            0
        );
        let (status, _) = self
            .request("GET", &format!("/app/dev/checkouts/{id}"), Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK);
        let original_csrf = std::mem::replace(&mut self.csrf, "00".repeat(32));
        let (status, _) = self
            .request("POST", &format!("/app/dev/checkouts/{id}"), json!({}))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        self.csrf = original_csrf;
        for _ in 0..2 {
            assert_eq!(
                self.request("POST", &format!("/app/dev/checkouts/{id}"), json!({}))
                    .await
                    .0,
                StatusCode::SEE_OTHER
            );
        }
        let (status, after) = self.request("GET", "/app/api/overview", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{after}");
        assert_eq!(
            after["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        assert_eq!(
            after["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
    }
}

#[tokio::test]
async fn journey_01_campaign_creation_and_restart_uses_verified_account_personal_tenant() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let campaign = create_bound_campaign(&mut browser).await;
        drop(browser.router);
        hosted.shutdown().await;
        let reopened = Hosted::open(fixture.config()).await.unwrap();
        browser.router = reopened.router();
        let (status, body) = browser
            .request("GET", "/app/api/overview", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        assert_eq!(
            body["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let row = connection.client.query_one(
            "SELECT count(*) FROM campaigns.campaign c JOIN accounts.tenant t USING (tenant_id) \
             JOIN accounts.account a ON a.account_id = t.owner_account_id \
             WHERE a.email_normalized = 'journey@example.test' AND c.campaign_id = $1",
            &[&df_types::CampaignId::from_hex(&campaign).unwrap().as_bytes().as_slice()],
        ).await.unwrap();
        assert_eq!(row.get::<_, i64>(0), 1);
        drop(connection);
        drop(browser);
        reopened.shutdown().await;
    })
    .await;
}

#[tokio::test]
#[ignore = "JOURNEY-01 campaign detail after restart awaits S1 campaign projection"]
async fn journey_01_campaign_detail_after_creation_and_restart_restores_balance() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let campaign = create_bound_campaign(&mut browser).await;
        drop(browser.router);
        hosted.shutdown().await;
        let reopened = Hosted::open(fixture.config()).await.unwrap();
        browser.router = reopened.router();
        let (status, body) = browser
            .request(
                "GET",
                &format!("/app/api/campaigns/{campaign}"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = browser
            .request("GET", "/app/api/overview", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        assert_eq!(
            body["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
        drop(browser);
        reopened.shutdown().await;
    })
    .await;
}

#[tokio::test]
#[ignore = "JOURNEY-01 opening the table awaits the placement owner (A1)"]
async fn journey_01_signup_verify_signin_topup_create_campaign_open_lobby_start_session() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let (status, draft) = browser
            .request("POST", "/app/api/campaigns/drafts", json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "JOURNEY-01 tenant binding: {draft}");
        let id = draft["draft_id"].as_str().unwrap();
        let draft = json!({
            "name": "Lantern Road",
            "adventure_id": "explore",
            "content_rating": "mature",
            "seat_count": 1,
            "hero_choice": "in_lobby",
            "has_voice": false,
            "pictures": "existing_art_only",
            "pace": "story",
            "custom_ceiling_cents_per_hour": null,
            "co_hosts_can_invite": false,
            "co_hosts_can_start": false,
            "co_hosts_can_export": false,
            "join_mode": "link_only",
            "funding": "sponsor"
        });
        for step in 1..=5 {
            assert_eq!(
                browser
                    .request(
                        "PUT",
                        &format!("/app/api/campaigns/drafts/{id}/steps/{step}"),
                        json!({"draft":draft})
                    )
                    .await
                    .0,
                StatusCode::OK
            );
        }
        let operation = browser.operation().await;
        let (status, campaign) = browser
            .request(
                "POST",
                &format!("/app/api/campaigns/drafts/{id}/finish"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{campaign}");
        let campaign = campaign["campaign_id"].as_str().unwrap();
        let operation = browser.operation().await;
        let (status, lobby) = browser
            .request(
                "POST",
                &format!("/app/api/campaigns/{campaign}/lobby"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{lobby}");
        let session = lobby["session_id"].as_str().unwrap();
        let (status, view) = browser
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/lobby"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        let quote = &view["funding_note"]["host_credit"];
        let operation = browser.operation().await;
        let (status, consented) = browser
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/lobby/funding/consent"),
                json!({
                    "price_version": quote["price_version"],
                    "hourly_micro_dollars": quote["hourly_micro_dollars"],
                    "cap_micro_dollars": quote["cap_micro_dollars"],
                    "terms_version": quote["terms_version"],
                    "operation": operation,
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{consented}");
        assert_eq!(
            consented["funding_note"]["host_credit"]["is_fundable"],
            true
        );
        let operation = browser.operation().await;
        let (status, chosen) = browser
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/lobby/character"),
                json!({
                    "choice": "template",
                    "reference": "12".repeat(16),
                    "operation": operation
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{chosen}");
        let operation = browser.operation().await;
        assert_eq!(
            browser
                .request(
                    "POST",
                    &format!("/app/api/sessions/{session}/lobby/microphone"),
                    json!({"prefers_typing":true,"permission":null,"operation":operation})
                )
                .await
                .0,
            StatusCode::OK
        );
        let operation = browser.operation().await;
        assert_eq!(
            browser
                .request(
                    "POST",
                    &format!("/app/api/sessions/{session}/lobby/ready"),
                    json!({"operation":operation})
                )
                .await
                .0,
            StatusCode::OK
        );
        // The Start route is gone: the session page shows the table that is not open yet.
        let (status, game) = browser
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/game"),
                json!(null),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{game}");
        assert_eq!(game["table"]["state"], "not_opened");
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn migration_failure_rolls_back_the_wrapped_first_migration_and_reruns_are_idempotent() {
    with_fixture(async |fixture| {
        let config = fixture.url.parse().unwrap();
        let mut connection = Connection::open(
            &config,
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let first = include_str!("../../df-persistence/migrations/0001_game_decisions.sql");
        let error = crate::database::apply(
            &mut connection,
            &[(1, first), (999, "SELECT journeywire_missing_function()")],
        )
        .await;
        assert!(matches!(
            error,
            Err(crate::database::DatabaseError::Migration { number: 999, .. })
        ));
        let row = connection
            .client
            .query_one("SELECT to_regnamespace('df_game') IS NULL", &[])
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0));
        crate::database::apply(&mut connection, &[(1, first)])
            .await
            .unwrap();
        crate::database::apply(&mut connection, &[(1, first)])
            .await
            .unwrap();
        let row = connection
            .client
            .query_one("SELECT count(*) FROM hosted.migration", &[])
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 1);
        drop(connection);
    })
    .await;
}

async fn with_fixture(test: impl for<'a> AsyncFnOnce(&'a Fixture)) {
    let fixture = Fixture::new().await;
    let outcome = std::panic::AssertUnwindSafe(test(&fixture))
        .catch_unwind()
        .await;
    fixture.finish().await;
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}

#[tokio::test]
async fn personal_tenant_migration_backfills_only_verified_accounts_with_scoped_grants() {
    with_fixture(async |fixture| {
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        connection
            .client
            .batch_execute(
                "CREATE SCHEMA accounts; SET search_path TO accounts; \
                 CREATE TABLE schema_migration (version integer PRIMARY KEY)",
            )
            .await
            .unwrap();
        connection
            .client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0005_accounts.sql"
            ))
            .await
            .unwrap();
        connection
            .client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0006_account_closure.sql"
            ))
            .await
            .unwrap();
        connection
            .client
            .batch_execute(
                "INSERT INTO accounts.account \
                 (account_id, email_normalized, email_display, status, credential_generation, \
                  created_at_ms, email_verified_at_ms) \
                 VALUES \
                 (decode(repeat('01',16),'hex'),'verified@example.test','verified@example.test',\
                  'active',1,1,2), \
                 (decode(repeat('02',16),'hex'),'unverified@example.test',\
                  'unverified@example.test','active',1,1,NULL)",
            )
            .await
            .unwrap();
        connection
            .client
            .batch_execute(include_str!(
                "../../df-persistence/migrations/0030_personal_tenants.sql"
            ))
            .await
            .unwrap();
        let row = connection
            .client
            .query_one(
                "SELECT count(*), bool_and(tenant_id <> owner_account_id \
                 AND octet_length(tenant_id) = 16 AND standing = 'active' \
                 AND restriction_reason IS NULL AND created_at IS NOT NULL) \
                 FROM accounts.tenant",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 1);
        assert!(row.get::<_, bool>(1));
        let row = connection
            .client
            .query_one(
                "SELECT has_table_privilege('df_accounts','accounts.tenant','SELECT') \
                 AND has_table_privilege('df_accounts','accounts.tenant','INSERT') \
                 AND has_table_privilege('df_accounts','accounts.tenant','UPDATE'), \
                 has_table_privilege('df_campaigns','accounts.tenant','SELECT'), \
                 has_table_privilege('df_campaigns','accounts.tenant','INSERT'), \
                 has_table_privilege('df_campaigns','accounts.tenant','UPDATE')",
                &[],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0));
        assert!(row.get::<_, bool>(1));
        assert!(!row.get::<_, bool>(2));
        assert!(!row.get::<_, bool>(3));
        drop(connection);
    })
    .await;
}

#[tokio::test]
async fn verification_replay_preserves_one_tenant_and_restriction_blocks_campaign_creation() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let row = connection
            .client
            .query_one(
                "SELECT tenant_id, owner_account_id FROM accounts.tenant",
                &[],
            )
            .await
            .unwrap();
        let tenant: Vec<u8> = row.get(0);
        let account: Vec<u8> = row.get(1);
        assert_ne!(tenant, account);
        let token = fixture.token().await;
        let (status, body) = browser
            .request(
                "POST",
                "/app/api/verify-email",
                json!({"token": token, "password": PASSWORD, "confirmation": PASSWORD}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = connection
            .client
            .query(
                "SELECT tenant_id FROM accounts.tenant WHERE owner_account_id = $1",
                &[&account],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get::<_, Vec<u8>>(0), tenant);
        let play = async |browser: &mut Browser, adventure: &str, replacing: Value| {
            let operation = browser.operation().await;
            browser
                .request(
                    "POST",
                    "/app/api/campaigns/play-now",
                    json!({"operation": operation, "adventure_id": adventure,
                        "replace_session_id": replacing}),
                )
                .await
        };
        // Drafts are retired (5f020176); creating a campaign is Play now.
        let (status, first) = play(&mut browser, "town-to-tomb", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        let offered = first["lobby"]["session_id"].clone();
        connection
            .client
            .execute(
                "UPDATE accounts.tenant SET standing = 'restricted', \
                 restriction_reason = 'operator' WHERE owner_account_id = $1",
                &[&account],
            )
            .await
            .unwrap();
        // Asking to replace the open table with another adventure is refused for a restricted host,
        // and the original lobby is left open (the new table is checked before the old one closes).
        let (status, _) = play(&mut browser, "painters-day", offered.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (_, dashboard) = browser
            .request("GET", "/app/api/campaigns", Value::Null)
            .await;
        let open_tables = dashboard["campaigns"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|campaign| campaign["live_session_id"].is_string())
            .count();
        assert_eq!(open_tables, 1, "{dashboard}");
        connection
            .client
            .execute(
                "UPDATE accounts.tenant SET standing = 'active', restriction_reason = NULL \
                 WHERE owner_account_id = $1",
                &[&account],
            )
            .await
            .unwrap();
        assert_eq!(
            play(&mut browser, "town-to-tomb", Value::Null).await.0,
            StatusCode::OK
        );
        let store = df_persistence::account_store::PostgresAccountStore::open(
            fixture.url.parse().unwrap(),
            df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
            1,
            df_persistence::account_closure::TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let directory = crate::campaign_accounts::Accounts::new(
            store,
            Connection::open(
                &fixture.url.parse().unwrap(),
                &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
            )
            .await
            .unwrap(),
        );
        let account_id = df_types::AccountId::from_bytes(&account).unwrap();
        for status in ["closing", "closed"] {
            connection
                .client
                .execute(
                    "UPDATE accounts.account SET status = $2, \
                     email_normalized = CASE WHEN $2 = 'closed' THEN NULL \
                     ELSE email_normalized END, \
                     email_display = CASE WHEN $2 = 'closed' THEN NULL ELSE email_display END \
                     WHERE account_id = $1",
                    &[&account, &status],
                )
                .await
                .unwrap();
            let profile = df_campaign::store::AccountDirectory::profile(&directory, account_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(profile.tenant, None);
            let row = connection
                .client
                .query_one(
                    "SELECT tenant_id FROM accounts.tenant WHERE owner_account_id = $1",
                    &[&account],
                )
                .await
                .unwrap();
            assert_eq!(row.get::<_, Vec<u8>>(0), tenant);
        }
        drop(directory);
        drop(connection);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn failed_tenant_insert_rolls_back_verification_password_and_token_consumption() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser
            .request("GET", "/app/api/session", Value::Null)
            .await;
        let operation = browser.operation().await;
        let (status, body) = browser
            .request(
                "POST",
                "/app/api/sign-up",
                json!({
                    "email": "journey@example.test",
                    "password": PASSWORD,
                    "is_adult": true,
                    "is_us_resident": true,
                    "accepts_terms": true,
                    "terms_version": "terms-2026-10",
                    "operation": operation
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let before: String = connection
            .client
            .query_one("SELECT phc_hash FROM accounts.password_credential", &[])
            .await
            .unwrap()
            .get(0);
        connection
            .client
            .batch_execute(
                "ALTER TABLE accounts.tenant ADD CONSTRAINT reject_tenant CHECK (false) NOT VALID",
            )
            .await
            .unwrap();
        let token = fixture.token().await;
        let request = json!({
            "token": token,
            "password": "the miller keeps a second key",
            "confirmation": "the miller keeps a second key"
        });
        let (status, body) = browser
            .request("POST", "/app/api/verify-email", request.clone())
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        let row = connection
            .client
            .query_one(
                "SELECT a.email_verified_at_ms IS NULL, a.credential_generation, p.phc_hash, \
                 t.consumed_at_ms IS NULL, (SELECT count(*) FROM accounts.tenant) \
                 FROM accounts.account a JOIN accounts.password_credential p USING(account_id) \
                 JOIN accounts.account_token t USING(account_id) WHERE t.purpose = 'verify_email'",
                &[],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0));
        assert_eq!(row.get::<_, i64>(1), 1);
        assert_eq!(row.get::<_, String>(2), before);
        assert!(row.get::<_, bool>(3));
        assert_eq!(row.get::<_, i64>(4), 0);
        connection
            .client
            .batch_execute("ALTER TABLE accounts.tenant DROP CONSTRAINT reject_tenant")
            .await
            .unwrap();
        let (status, body) = browser
            .request("POST", "/app/api/verify-email", request)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            connection
                .client
                .query_one("SELECT count(*) FROM accounts.tenant", &[])
                .await
                .unwrap()
                .get::<_, i64>(0),
            1
        );
        drop(connection);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// A campaign for the signed-in host through Play now (the drafts API was retired in 5f020176,
/// "Portal: remove the campaign wizard's endpoints"). Without a seen quote it opens the table and
/// its lobby and consents nothing; a repeat with the same operation returns the same campaign.
async fn create_bound_campaign(browser: &mut Browser) -> String {
    let operation = browser.operation().await;
    let request = json!({"operation": operation});
    let (status, created) = browser
        .request("POST", "/app/api/campaigns/play-now", request.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let (_, repeated) = browser
        .request("POST", "/app/api/campaigns/play-now", request)
        .await;
    assert_eq!(repeated["campaign_id"], created["campaign_id"]);
    created["campaign_id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_bound_tenants_lobby_quote_and_start_blockers_persist_across_a_restart() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let campaign = create_bound_campaign(&mut browser).await;
        let operation = browser.operation().await;
        let path = format!("/app/api/campaigns/{campaign}/lobby");
        let (status, opened) = browser
            .request("POST", &path, json!({"operation":operation}))
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let operation = browser.operation().await;
        assert_eq!(
            browser
                .request("POST", &path, json!({"operation":operation}))
                .await
                .1,
            opened
        );
        let session = opened["session_id"].as_str().unwrap();
        let path = format!("/app/api/sessions/{session}/lobby");
        // The hero is chosen in the game now (cd1b49ca, "Play now: one click ... one lobby"): the
        // lobby has no character, microphone or ready routes, so the lobby is read directly.
        let (status, ready) = browser.request("GET", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{ready}");
        assert_eq!(ready["members"][0]["is_me"], true);
        assert_eq!(
            ready["funding_note"]["host_credit"]["available_micro_dollars"],
            30_000_000
        );
        assert_eq!(ready["funding_note"]["host_credit"]["is_fundable"], false);
        assert_eq!(
            ready["funding_note"]["host_credit"]["consented_at_ms"],
            Value::Null
        );
        assert!(
            ready["start_blockers"]
                .as_array()
                .unwrap()
                .contains(&json!("funding_not_ready"))
        );
        // The $30 wallet is real; it has not been consented/allocated to this session.
        // A successful balance read must not silently approve sponsorship.
        drop(browser.router);
        hosted.shutdown().await;
        let reopened = Hosted::open(fixture.config()).await.unwrap();
        browser.router = reopened.router();
        let (status, view) = browser.request("GET", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["members"][0]["is_me"], true);
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let consumed = connection
            .client
            .query_one(
                "SELECT f.last_event_seq = c.event_seq \
                 AND (SELECT count(*) FROM finance.funding_effect e \
                      WHERE e.campaign_id = c.campaign_id) = c.event_seq \
                 FROM finance.funding_feed_position f \
                 JOIN campaigns.campaign c USING (campaign_id)",
                &[],
            )
            .await
            .unwrap();
        assert!(consumed.get::<_, bool>(0));
        drop(connection);
        drop(browser);
        reopened.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn session_start_requires_a_live_owner_fence_and_freezes_the_ready_roster() {
    use df_campaign::lobby_state::SeatedMember;
    use df_campaign::store::{SessionDirectory, SessionPhase};
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let campaign = create_bound_campaign(&mut browser).await;
        let campaign = df_types::CampaignId::from_hex(&campaign).unwrap();
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let connection = Connection::open(&fixture.url.parse().unwrap(), &transport)
            .await
            .unwrap();
        let sessions = crate::campaign_sessions::Sessions::new(connection);
        let (session, phase) = sessions.open_session(campaign).await.unwrap();
        assert_eq!(phase, SessionPhase::Lobby);
        let db = Connection::open(&fixture.url.parse().unwrap(), &transport)
            .await
            .unwrap();
        let row = db
            .client
            .query_one(
                "SELECT member_id, account_id FROM campaigns.campaign_member \
                 WHERE campaign_id = $1",
                &[&campaign.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let member = df_types::MemberId::from_bytes(&row.get::<_, Vec<u8>>(0)).unwrap();
        let account = df_types::AccountId::from_bytes(&row.get::<_, Vec<u8>>(1)).unwrap();
        db.client
            .execute(
                "INSERT INTO campaigns.lobby_member \
                 (session_id, member_id, campaign_id, character_choice, character_ref, ready, \
                  updated_at_ms) \
                 VALUES ($1, $2, $3, 'template', $4, true, 1)",
                &[
                    &session.as_bytes().as_slice(),
                    &member.as_bytes().as_slice(),
                    &campaign.as_bytes().as_slice(),
                    &vec![12_u8; 16],
                ],
            )
            .await
            .unwrap();
        let roster = [SeatedMember { member, account }];
        assert_eq!(
            sessions.start_session(session, campaign, &roster).await,
            Err(df_campaign::errors::StoreError::FenceStale)
        );
        assert_eq!(
            sessions.session(session).await.unwrap().unwrap().phase,
            SessionPhase::Lobby
        );
        // Fixture-only O1 owner. The production adapter never inserts or renews this fence.
        db.client
            .execute(
                "INSERT INTO df_runtime.campaign_owners \
                 (tenant_id, campaign_id, recovery_epoch, claim_seq, state, placement_id, \
                  lease_until) \
                 SELECT tenant_id, campaign_id, 1, 1, 'serving', $2, \
                        clock_timestamp() + interval '1 hour' \
                 FROM campaigns.campaign WHERE campaign_id = $1",
                &[&campaign.as_bytes().as_slice(), &vec![13_u8; 16]],
            )
            .await
            .unwrap();
        sessions
            .start_session(session, campaign, &roster)
            .await
            .unwrap();
        assert_eq!(
            sessions.session(session).await.unwrap().unwrap().phase,
            SessionPhase::PreparingFundingOpen
        );
        let row = db
            .client
            .query_one(
                "SELECT frozen_at_ms IS NOT NULL FROM campaigns.lobby_member \
                 WHERE session_id = $1 AND member_id = $2",
                &[
                    &session.as_bytes().as_slice(),
                    &member.as_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0));
        drop(sessions);
        drop(db);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn the_session_page_reports_not_open_to_a_host_and_ended_when_it_ended() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut host = Browser::new(hosted.router());
        host.verified(fixture).await;
        let operation = host.operation().await;
        let (status, opened) = host
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        assert_eq!(
            opened["lobby"]["has_started"], false,
            "Play now only opens: {opened}"
        );
        let session = opened["lobby"]["session_id"].as_str().unwrap().to_owned();
        let game = format!("/app/api/sessions/{session}/game");
        let (status, view) = host.request("GET", &game, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["table"], json!({"state": "not_opened"}));
        assert_eq!(view["can_manage"], true);
        assert_eq!(
            view["offered_action"],
            Value::Null,
            "no placement owner yet"
        );
        // Resume lands here: a lobby whose credit is not approved says so and links to it.
        assert_eq!(view["funding_needed"], true, "{view}");
        assert!(view.get("display_url").is_none() && view.get("join_url").is_none());
        // The manager's open is refused as not openable; nothing is placed.
        let operation = host.operation().await;
        let (status, refused) = host
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/open-table"),
                json!({"operation": operation, "revision": view["revision"]}),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["reason"], "not_openable");
        // Someone outside the campaign sees a missing session, and cannot act on it.
        let mut stranger = Browser::new(hosted.router());
        stranger.verified_as(fixture, "stranger@example.test").await;
        assert_eq!(
            stranger.request("GET", &game, Value::Null).await.0,
            StatusCode::NOT_FOUND
        );
        let operation = stranger.operation().await;
        let (status, _) = stranger
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/restart"),
                json!({"operation": operation, "revision": 1}),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // The hosted placement does not wait for a page's acknowledgement: that route is an
        // unknown path for a member, a stranger and a session that does not exist alike.
        let seen = format!("/app/api/sessions/{session}/seen");
        let body = json!({"revision": view["revision"], "step": "not_opened"});
        for (name, status) in [
            ("host", host.request("POST", &seen, body.clone()).await.0),
            (
                "stranger",
                stranger.request("POST", &seen, body.clone()).await.0,
            ),
            (
                "missing",
                host.request(
                    "POST",
                    &format!("/app/api/sessions/{}/seen", "ab".repeat(16)),
                    body.clone(),
                )
                .await
                .0,
            ),
        ] {
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
        }
        // The session ends while the lobby still has its funding blocker: the page says ended.
        let db = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let session_id = df_types::SessionId::from_hex(&session).unwrap();
        db.client
            .execute(
                "UPDATE df_runtime.table_sessions SET phase = 'ended', \
                 ended_at = clock_timestamp() WHERE session_id = $1",
                &[&session_id.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        let (status, ended) = host.request("GET", &game, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{ended}");
        assert_eq!(
            ended["table"],
            json!({"state": "stopped", "reason": "ended"})
        );
        assert_eq!(ended["offered_action"], Value::Null);
        assert_ne!(ended["revision"], view["revision"], "ending is a new state");
        assert_eq!(ended["funding_needed"], false);
        drop(db);
        drop(stranger);
        drop(host);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn a_table_actions_audit_record_carries_the_requests_trace() {
    with_fixture(async |fixture| {
        // The telemetry store lives where the diagnostic reader accepts a root (as the telemetry
        // tests' do), under a name of its own, and goes with the test.
        let telemetry_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("artifacts/tmp/agents/OBSEXPORT/data")
            .join(format!("journey-{}", fixture.database));
        std::fs::create_dir_all(telemetry_dir.parent().unwrap()).unwrap();
        struct Removed(PathBuf);
        impl Drop for Removed {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _removed = Removed(telemetry_dir.clone());
        let hosted = Hosted::open(fixture.config_in(Some(&telemetry_dir)))
            .await
            .unwrap();
        let mut host = Browser::new(hosted.router());
        host.verified(fixture).await;
        let operation = host.operation().await;
        let (status, opened) = host
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let session = opened["lobby"]["session_id"].as_str().unwrap().to_owned();
        let (_, view) = host
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/game"),
                Value::Null,
            )
            .await;
        host.traceparent = Some(format!("00-{}-{}-01", "7a".repeat(16), "8b".repeat(8)));
        let operation = host.operation().await;
        // The hosted table is not open to place: the action is admitted, runs on its own task
        // and ends refused. Its record must still carry the request's trace.
        let (status, refused) = host
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/open-table"),
                json!({"operation": operation, "revision": view["revision"]}),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        drop(host);
        hosted.shutdown().await;
        let mut reader = df_telemetry::DiagnosticReader::open(&telemetry_dir).unwrap();
        let page = reader
            .query(
                &df_telemetry::QueryFilter {
                    trace: Some([0x7a; 16]),
                    ..Default::default()
                },
                0,
                100,
            )
            .unwrap();
        let has = |record: &df_telemetry::RecordView, text: &str| {
            record
                .otlp
                .windows(text.len())
                .any(|window| window == text.as_bytes())
        };
        assert!(
            page.records.iter().any(|record| {
                record.signal == df_observe::Signal::Logs && has(record, "portal.table_action")
            }),
            "the action's audit record is in the request's trace"
        );
        drop(reader);
    })
    .await;
}

#[tokio::test]
async fn play_now_open_never_reopens_a_campaign_whose_table_ended() {
    use df_campaign::store::{SessionDirectory, SessionPhase};
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let campaign = create_bound_campaign(&mut browser).await;
        let campaign = df_types::CampaignId::from_hex(&campaign).unwrap();
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let sessions = crate::campaign_sessions::Sessions::new(
            Connection::open(&fixture.url.parse().unwrap(), &transport)
                .await
                .unwrap(),
        );
        let (session, phase) = sessions
            .open_first_session(campaign)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(phase, SessionPhase::Lobby);
        // Its retry finds the same live lobby.
        assert_eq!(
            sessions.open_first_session(campaign).await.unwrap(),
            Some((session, SessionPhase::Lobby))
        );
        let db = Connection::open(&fixture.url.parse().unwrap(), &transport)
            .await
            .unwrap();
        db.client
            .execute(
                "UPDATE df_runtime.table_sessions \
                 SET phase = 'ended', ended_at = clock_timestamp() \
                 WHERE session_id = $1",
                &[&session.as_bytes().as_slice()],
            )
            .await
            .unwrap();
        // Play now's open of the same campaign opens nothing once its table ended.
        assert_eq!(sessions.open_first_session(campaign).await.unwrap(), None);
        let count = "SELECT count(*) FROM df_runtime.table_sessions WHERE campaign_id = $1";
        let sessions_of = async || -> i64 {
            db.client
                .query_one(count, &[&campaign.as_bytes().as_slice()])
                .await
                .unwrap()
                .get(0)
        };
        assert_eq!(sessions_of().await, 1);
        // The campaign page's own open still starts its next session.
        let (next, _) = sessions.open_session(campaign).await.unwrap();
        assert_ne!(next, session);
        assert_eq!(sessions_of().await, 2);
        drop(sessions);
        drop(db);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn fundingwire_journey_01_through_consent_and_cancel_before_start() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let campaign = create_bound_campaign(&mut browser).await;
        let operation = browser.operation().await;
        let (status, opened) = browser
            .request(
                "POST",
                &format!("/app/api/campaigns/{campaign}/lobby"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let session = opened["session_id"].as_str().unwrap();
        let path = format!("/app/api/sessions/{session}/lobby");
        let (status, view) = browser.request("GET", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        let quote = &view["funding_note"]["host_credit"];
        assert_eq!(quote["hourly_micro_dollars"], 3_000_000);
        assert_eq!(quote["is_fundable"], false);
        let operation = browser.operation().await;
        let (status, consented) = browser
            .request(
                "POST",
                &format!("{path}/funding/consent"),
                json!({
                    "price_version": quote["price_version"],
                    "hourly_micro_dollars": quote["hourly_micro_dollars"],
                    "cap_micro_dollars": quote["cap_micro_dollars"],
                    "terms_version": quote["terms_version"],
                    "operation": operation,
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{consented}");
        assert_eq!(
            consented["funding_note"]["host_credit"]["is_fundable"],
            true
        );
        let (status, balance) = browser
            .request("GET", "/app/api/overview", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{balance}");
        assert_eq!(balance["balance"]["allocated_micro_dollars"], 0);
        assert_eq!(
            balance["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        assert_eq!(
            balance["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
        // The Start route is gone: the table opens from the session page, and until placement
        // (A1) lands the page says tables are not open for play yet and offers nothing.
        let operation = browser.operation().await;
        let (status, started) = browser
            .request(
                "POST",
                &format!("{path}/start"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{started}");
        assert_eq!(started["reason"], "not_openable");
        let (status, game) = browser
            .request(
                "GET",
                &format!("/app/api/sessions/{session}/game"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{game}");
        assert_eq!(game["table"]["state"], "not_opened");
        assert_eq!(game["offered_action"], Value::Null);
        assert_eq!(game["can_manage"], true);
        let (status, allocated) = browser
            .request("GET", "/app/api/overview", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{allocated}");
        assert_eq!(allocated["balance"]["allocated_micro_dollars"], 0);
        let operation = browser.operation().await;
        let (status, cancelled) = browser
            .request(
                "POST",
                &format!("{path}/cancel"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{cancelled}");
        let (status, released) = browser
            .request("GET", "/app/api/overview", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{released}");
        assert_eq!(released["balance"]["allocated_micro_dollars"], 0);
        assert_eq!(
            released["balance"]["purchased_available_micro_dollars"],
            20_000_000
        );
        assert_eq!(
            released["balance"]["promotional_available_micro_dollars"],
            10_000_000
        );
        let operation = browser.operation().await;
        let (status, replay) = browser
            .request(
                "POST",
                &format!("{path}/cancel"),
                json!({"operation":operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        assert_eq!(
            browser
                .request("GET", "/app/api/overview", Value::Null)
                .await
                .1["balance"],
            released["balance"]
        );
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// Play now over the real Postgres path: the dashboard lists the catalog, a named Play now creates
/// that adventure's campaign and opens its lobby without consenting, and only a request carrying
/// the quote the lobby showed records credit consent (a different quote is refused and records
/// nothing).
#[tokio::test]
async fn play_now_creates_the_chosen_campaign_and_consents_only_to_the_seen_quote() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        browser.top_up().await;
        let (status, dashboard) = browser
            .request("GET", "/app/api/campaigns", Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{dashboard}");
        let listed: Vec<&str> = dashboard["adventures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|adventure| adventure["adventure_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            listed,
            ["explore", "story-quests", "town-to-tomb", "painters-day"]
        );
        // No quote: the table opens, the price is shown, nothing is consented.
        let operation = browser.operation().await;
        let (status, opened) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        assert_eq!(opened["lobby"]["campaign_name"], "Town to Tomb");
        let quote = opened["lobby"]["funding_note"]["host_credit"].clone();
        assert!(quote["consented_at_ms"].is_null(), "{opened}");
        // A quote that is not the one shown is refused and consents nothing.
        let operation = browser.operation().await;
        let (status, stale) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb", "quote": {
                    "session_id": opened["lobby"]["session_id"],
                    "price_version": vec![7; 16],
                    "hourly_micro_dollars": quote["hourly_micro_dollars"],
                    "cap_micro_dollars": quote["cap_micro_dollars"],
                    "terms_version": quote["terms_version"],
                }}),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{stale}");
        assert_eq!(stale["refusal"], "price_changed");
        let session = opened["lobby"]["session_id"].as_str().unwrap();
        let path = format!("/app/api/sessions/{session}/lobby");
        let (_, still) = browser.request("GET", &path, Value::Null).await;
        assert!(still["funding_note"]["host_credit"]["consented_at_ms"].is_null());
        // The quote that was shown is consented to.
        let operation = browser.operation().await;
        let (status, seen) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "town-to-tomb", "quote": {
                    "session_id": opened["lobby"]["session_id"],
                    "price_version": quote["price_version"],
                    "hourly_micro_dollars": quote["hourly_micro_dollars"],
                    "cap_micro_dollars": quote["cap_micro_dollars"],
                    "terms_version": quote["terms_version"],
                }}),
            )
            .await;
        // Consent is recorded and the table is open; Play now never starts anything, so the
        // click is answered as soon as the credit is approved and the host goes on to the table
        // page, which opens the table once placement is there (#1833).
        assert_eq!(status, StatusCode::OK, "{seen}");
        assert_eq!(seen["lobby"]["has_started"], false);
        assert_eq!(seen["lobby"]["start_blockers"], json!([]));
        let (_, consented) = browser.request("GET", &path, Value::Null).await;
        assert!(!consented["funding_note"]["host_credit"]["consented_at_ms"].is_null());
        // The durable campaign carries the catalog adventure and the host's seat.
        let connection = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let campaign =
            df_commerce::finance_ids::unhex(opened["campaign_id"].as_str().unwrap()).unwrap();
        let row = connection
            .client
            .query_one(
                "SELECT adventure_kind, seat_count FROM campaigns.campaign WHERE campaign_id = $1",
                &[&campaign.as_slice()],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "town-to-tomb");
        assert_eq!(row.get::<_, i32>(1), 2);
        // An adventure outside the catalog is refused.
        let operation = browser.operation().await;
        let (status, unknown) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation, "adventure_id": "homebrew"}),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{unknown}");
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// Replacing an open table over the real PostgreSQL path writes its durable binding (the receipt
/// namespaces the schema admits since migration 0069), replays as the same table, refuses a changed
/// request under the same key, and never opens a second lobby after the first was cancelled.
#[tokio::test]
async fn replacing_a_table_writes_a_real_binding_and_replays_it() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let operation = browser.operation().await;
        let (status, first) = browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        let replace_operation = browser.operation().await;
        let request = json!({"operation": replace_operation, "adventure_id": "town-to-tomb",
            "replace_session_id": first["lobby"]["session_id"]});
        let (status, replaced) = browser
            .request("POST", "/app/api/campaigns/play-now", request.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{replaced}");
        assert_eq!(replaced["lobby"]["campaign_name"], "Town to Tomb");
        let (status, replayed) = browser
            .request("POST", "/app/api/campaigns/play-now", request.clone())
            .await;
        assert_eq!(status, StatusCode::OK, "{replayed}");
        assert_eq!(replayed["campaign_id"], replaced["campaign_id"]);
        assert_eq!(
            replayed["lobby"]["session_id"],
            replaced["lobby"]["session_id"]
        );
        let mut changed = request.clone();
        changed["adventure_id"] = json!("painters-day");
        let (_, refused) = browser
            .request("POST", "/app/api/campaigns/play-now", changed)
            .await;
        assert_eq!(refused["refusal"], "table_already_open", "{refused}");
        let db = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let count = async |namespace: &str| -> i64 {
            db.client
                .query_one(
                    "SELECT count(*) FROM campaigns.campaign_operation WHERE namespace = $1",
                    &[&namespace],
                )
                .await
                .unwrap()
                .get(0)
        };
        assert_eq!(count("play_now_replacement").await, 1);
        assert_eq!(count("play_now_replacement_opened").await, 1);
        // The new lobby is cancelled; the same key never opens another.
        let session = replaced["lobby"]["session_id"].as_str().unwrap();
        let cancel_operation = browser.operation().await;
        let (status, cancelled) = browser
            .request(
                "POST",
                &format!("/app/api/sessions/{session}/lobby/cancel"),
                json!({"operation": cancel_operation}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{cancelled}");
        let (_, withdrawn) = browser
            .request("POST", "/app/api/campaigns/play-now", request)
            .await;
        assert_eq!(withdrawn["refusal"], "table_withdrawn", "{withdrawn}");
        let live: i64 = db
            .client
            .query_one(
                "SELECT count(*) FROM df_runtime.table_sessions WHERE phase <> 'ended'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(live, 0);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// One open table per host is enforced by the database, not by a snapshot check: two lobbies opened
/// at the same moment for two campaigns of the same owner cannot both succeed.
#[tokio::test]
async fn two_concurrent_lobby_opens_for_one_host_leave_exactly_one_open_table() {
    use df_campaign::{errors::StoreError, store::SessionDirectory};
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let db = Connection::open(&fixture.url.parse().unwrap(), &transport)
            .await
            .unwrap();
        let owner: Vec<u8> = db
            .client
            .query_one("SELECT owner_account_id FROM accounts.tenant LIMIT 1", &[])
            .await
            .unwrap()
            .get(0);
        let tenant: Vec<u8> = db
            .client
            .query_one("SELECT tenant_id FROM accounts.tenant LIMIT 1", &[])
            .await
            .unwrap()
            .get(0);
        let mut campaigns = Vec::new();
        for number in [1_u8, 2] {
            let id = [number; 16];
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign \
                     (campaign_id,tenant_id,owner_account_id,name,seat_count,status,\
                      created_at_ms,last_event_at_ms,feed_epoch) \
                     VALUES ($1,$2,$3,'Table',1,'active',1,1,$1)",
                    &[&id.as_slice(), &tenant, &owner],
                )
                .await
                .unwrap();
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign_member \
                     (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
                     VALUES ($1,$1,$2,'host',true,'active',1)",
                    &[&id.as_slice(), &owner],
                )
                .await
                .unwrap();
            campaigns.push(df_types::CampaignId::from_bytes(&id).unwrap());
        }
        let first = crate::campaign_sessions::Sessions::new(
            Connection::open(&fixture.url.parse().unwrap(), &transport)
                .await
                .unwrap(),
        );
        let second = crate::campaign_sessions::Sessions::new(
            Connection::open(&fixture.url.parse().unwrap(), &transport)
                .await
                .unwrap(),
        );
        let (one, two) = tokio::join!(
            first.open_session(campaigns[0]),
            second.open_session(campaigns[1])
        );
        let opened = [&one, &two].iter().filter(|result| result.is_ok()).count();
        let refused = [&one, &two]
            .iter()
            .filter(|result| matches!(result, Err(StoreError::TableOpen)))
            .count();
        assert_eq!((opened, refused), (1, 1), "{one:?} {two:?}");
        let open: i64 = db
            .client
            .query_one(
                "SELECT count(*) FROM df_runtime.table_sessions WHERE phase <> 'ended'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(open, 1);
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

/// Two Play now requests racing for one host leave one table and one campaign: the loser is
/// refused and its just-created campaign is withdrawn, so the dashboard shows exactly one.
#[tokio::test]
async fn concurrent_play_nows_leave_one_campaign_and_one_table_on_the_dashboard() {
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut first = Browser::new(hosted.router());
        first.verified(fixture).await;
        let mut second = first.clone();
        let (operation_one, operation_two) = (first.operation().await, second.operation().await);
        let (one, two) = tokio::join!(
            first.request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation_one, "adventure_id": "explore"}),
            ),
            second.request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": operation_two, "adventure_id": "painters-day"}),
            )
        );
        let statuses = [one.0, two.0];
        assert_eq!(
            statuses
                .iter()
                .filter(|status| **status == StatusCode::OK)
                .count(),
            1,
            "{one:?} {two:?}"
        );
        let loser = if one.0 == StatusCode::OK { &two } else { &one };
        assert_eq!(loser.1["refusal"], "table_already_open", "{loser:?}");
        let (_, dashboard) = first
            .request("GET", "/app/api/campaigns", Value::Null)
            .await;
        let campaigns = dashboard["campaigns"].as_array().unwrap();
        assert_eq!(campaigns.len(), 1, "{dashboard}");
        // The loser's operation replays as the same refusal, never as the withdrawn campaign.
        let (loser_operation, loser_adventure, mut loser_browser) = if one.0 == StatusCode::OK {
            (operation_two.clone(), "painters-day", second.clone())
        } else {
            (operation_one.clone(), "explore", first.clone())
        };
        let (status, replay) = loser_browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": loser_operation, "adventure_id": loser_adventure}),
            )
            .await;
        assert_ne!(status, StatusCode::OK, "{replay}");
        assert_eq!(replay["refusal"], "table_already_open", "{replay}");
        // After the winning table closes, the loser's operation never reports a table that is no
        // longer open: if its campaign was created and withdrawn, the answer is `table_withdrawn`
        // (press Play now again); if the pre-check refused it before any campaign existed, the
        // same operation simply succeeds now.
        let db = Connection::open(
            &fixture.url.parse().unwrap(),
            &df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        db.client
            .execute(
                "UPDATE df_runtime.table_sessions \
                 SET phase = 'ended', ended_at = clock_timestamp()",
                &[],
            )
            .await
            .unwrap();
        let (status, after) = loser_browser
            .request(
                "POST",
                "/app/api/campaigns/play-now",
                json!({"operation": loser_operation, "adventure_id": loser_adventure}),
            )
            .await;
        if status != StatusCode::OK {
            assert_eq!(after["refusal"], "table_withdrawn", "{after}");
        }
        assert!(campaigns[0]["live_session_id"].is_string());
        drop(first);
        hosted.shutdown().await;
    })
    .await;
}

/// The lock-order check: for each of several campaigns that have no lobby yet, a settings save
/// (account status, then campaign row) races the lobby INSERT (account status, host advisory lock,
/// campaign row, then the new session row, whose foreign key references the campaign row). Neither
/// may deadlock or fail. Racing Start is not covered here: it needs a runtime placement (#1833).
#[tokio::test]
async fn settings_saves_and_lobby_inserts_on_one_campaign_never_deadlock() {
    use df_campaign::store::SessionDirectory;
    with_fixture(async |fixture| {
        let hosted = Hosted::open(fixture.config()).await.unwrap();
        let mut browser = Browser::new(hosted.router());
        browser.verified(fixture).await;
        let transport = df_persistence::postgres_tls::PostgresTransport::PlaintextLoopbackOnly;
        let db = Connection::open(&fixture.url.parse().unwrap(), &transport)
            .await
            .unwrap();
        let owner: Vec<u8> = db
            .client
            .query_one("SELECT owner_account_id FROM accounts.tenant LIMIT 1", &[])
            .await
            .unwrap()
            .get(0);
        let tenant: Vec<u8> = db
            .client
            .query_one("SELECT tenant_id FROM accounts.tenant LIMIT 1", &[])
            .await
            .unwrap()
            .get(0);
        let sessions = crate::campaign_sessions::Sessions::new(
            Connection::open(&fixture.url.parse().unwrap(), &transport)
                .await
                .unwrap(),
        );
        for round in 0..8_u8 {
            let id = [40 + round; 16];
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign \
                     (campaign_id,tenant_id,owner_account_id,name,seat_count,status,\
                      created_at_ms,last_event_at_ms,feed_epoch) \
                     VALUES ($1,$2,$3,'Table',1,'active',1,1,$1)",
                    &[&id.as_slice(), &tenant, &owner],
                )
                .await
                .unwrap();
            db.client
                .execute(
                    "INSERT INTO campaigns.campaign_member \
                     (member_id,campaign_id,account_id,role,holds_seat,status,joined_at_ms) \
                     VALUES ($1,$1,$2,'host',true,'active',1)",
                    &[&id.as_slice(), &owner],
                )
                .await
                .unwrap();
            let campaign = df_types::CampaignId::from_bytes(&id).unwrap();
            let path = format!(
                "/app/api/campaigns/{}/settings",
                df_commerce::finance_ids::hex(&id)
            );
            let (status, settings) = browser.request("GET", &path, Value::Null).await;
            assert_eq!(status, StatusCode::OK, "round {round}: {settings}");
            let mut draft = settings["draft"].clone();
            draft["adventure_id"] = json!("explore");
            draft["content_rating"] = json!("mature");
            let (saved, opened) = tokio::join!(
                browser.request("PUT", &path, json!({"draft": draft})),
                sessions.open_session(campaign)
            );
            assert_eq!(saved.0, StatusCode::OK, "round {round}: {:?}", saved.1);
            assert!(opened.is_ok(), "round {round}: {opened:?}");
            // End this table the way `finance.cancel_host_lobby` does (phase and `ended_at`
            // together, as the table's check requires), so the next round inserts a fresh session
            // under the one-table rule.
            db.client
                .execute(
                    "UPDATE df_runtime.table_sessions \
                     SET phase = 'ended', ended_at = clock_timestamp() WHERE campaign_id = $1",
                    &[&id.as_slice()],
                )
                .await
                .unwrap();
        }
        drop(browser);
        hosted.shutdown().await;
    })
    .await;
}

#[tokio::test]
async fn fundingwire_startup_without_migrator_publishes_customer_prices_idempotently() {
    with_fixture(async |fixture| {
        let config = fixture.config();
        let accounts = df_persistence::account_store::PostgresAccountStore::open(
            config.database.clone(),
            config.transport.clone(),
            1,
            df_persistence::account_closure::TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        drop(accounts);
        let mut db = Connection::open(&config.database, &config.transport)
            .await
            .unwrap();
        // The deployment migrator installs schema before a serving instance publishes its prices.
        crate::database::apply(
            &mut db,
            &[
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
                    include_str!(
                        "../../df-persistence/migrations/0023_finance_refunds_disputes.sql"
                    ),
                ),
                (
                    24,
                    include_str!("../../df-persistence/migrations/0024_finance_boundary.sql"),
                ),
                (
                    31,
                    include_str!("../../df-persistence/migrations/0031_host_funding.sql"),
                ),
                (100, include_str!("../migrations/0100_stripe_checkout.sql")),
                (101, include_str!("../migrations/0101_paypal_checkout.sql")),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            db.client
                .query_one("SELECT count(*) FROM finance.price_version", &[])
                .await
                .unwrap()
                .get::<_, i64>(0),
            0
        );
        for _ in 0..2 {
            let mut config = fixture.config();
            config.migrate_database = None;
            let hosted = Hosted::open(config).await.unwrap();
            hosted.shutdown().await;
            let row = db
                .client
                .query_one("SELECT count(*) FROM finance.price_version", &[])
                .await
                .unwrap();
            assert_eq!(row.get::<_, i64>(0), 1);
            let prices: Value =
                serde_json::from_slice(include_bytes!("../../../content/customer-prices.json"))
                    .unwrap();
            let version: Vec<u8> = db
                .client
                .query_one("SELECT price_version_id FROM finance.price_version", &[])
                .await
                .unwrap()
                .get(0);
            assert_eq!(
                df_commerce::finance_ids::hex(&version),
                prices["price_version_id"].as_str().unwrap()
            );
        }
        drop(db);
    })
    .await;
}

#[path = "journey_account_tests.rs"]
mod account_pages;

#[path = "journey_operator_tests.rs"]
mod operator_console;
