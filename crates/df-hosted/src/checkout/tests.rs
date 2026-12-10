//! Loopback Stripe and scratch PostgreSQL exercise the real payment boundary.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Form, State},
    http::{HeaderMap, Request, StatusCode},
    routing::post,
};
use futures::FutureExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use df_persistence::{
    account_closure::TimeoutPolicy, account_store::PostgresAccountStore,
    postgres_tls::PostgresTransport,
};

use super::*;

const ORIGIN: &str = "http://127.0.0.1:8099";
const SECRET: &str = "whsec_stripelock_fixture";
fn account() -> AccountId {
    AccountId::from_bytes(&[51; 16]).unwrap()
}

#[derive(Clone, Copy, Default)]
enum Reply {
    #[default]
    Session,
    Redirect,
    Unavailable,
    ForeignUrl,
    Live,
    Large,
    Held,
}

struct Control {
    is_blocked: AtomicBool,
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            is_blocked: AtomicBool::new(false),
            entered: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
        }
    }
}

/// What the fake Stripe reports of one payment: its charge and refunded total, and its disputes.
type FakeIntentState = (Option<(String, u64)>, Vec<Value>);

#[derive(Default)]
struct Requests {
    rows: tokio::sync::Mutex<Vec<BTreeMap<String, String>>>,
    reply: Reply,
    control: Option<Arc<Control>>,
    /// Payment intent to `(session id, operation)`: what Stripe answers when asked which checkout
    /// created an intent.
    intents: std::sync::Mutex<BTreeMap<String, (String, String)>>,
    /// A status the session lookup answers with instead of the sessions, to model an outage.
    lookup_status: std::sync::Mutex<Option<StatusCode>>,
    /// What Stripe answers when one session is read back, by session id.
    sessions: std::sync::Mutex<BTreeMap<String, Value>>,
    /// Charge to payment intent, for a dispute that names only its charge.
    charges: std::sync::Mutex<BTreeMap<String, String>>,
    /// Payment intent to its latest charge `(id, refunded)` and its disputes.
    intent_states: std::sync::Mutex<BTreeMap<String, FakeIntentState>>,
}

struct FakeStripe {
    endpoint: String,
    requests: Arc<Requests>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeStripe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeStripe {
    async fn new() -> Self {
        Self::with_reply(Reply::Session).await
    }

    async fn with_reply(reply: Reply) -> Self {
        Self::build(reply, None).await
    }

    async fn controlled() -> Self {
        Self::build(Reply::Held, Some(Arc::new(Control::default()))).await
    }

    async fn build(reply: Reply, control: Option<Arc<Control>>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "http://{}/v1/checkout/sessions",
            listener.local_addr().unwrap()
        );
        let requests = Arc::new(Requests {
            reply,
            control,
            ..Requests::default()
        });
        let app = Router::new()
            .route(
                "/v1/checkout/sessions",
                post(create_session).get(list_sessions),
            )
            .route(
                "/v1/checkout/sessions/{id}",
                axum::routing::get(read_session),
            )
            .route("/v1/charges/{id}", axum::routing::get(read_charge))
            .route("/v1/payment_intents/{id}", axum::routing::get(read_intent))
            .route("/v1/disputes", axum::routing::get(list_disputes))
            .with_state(Arc::clone(&requests));
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            endpoint,
            requests,
            task,
        }
    }

    fn settings(&self) -> Settings {
        let mut settings = Settings::parse(&|key| match key {
            "DF_STRIPE_SECRET_KEY" => Some("sk_test_stripelock_fixture".to_owned()),
            "DF_STRIPE_WEBHOOK_SECRET" => Some(SECRET.to_owned()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        settings.endpoint = Some(self.endpoint.clone());
        settings
    }

    fn control(&self) -> &Arc<Control> {
        self.requests.control.as_ref().unwrap()
    }

    /// Makes Stripe report the session of `operation` as it stands: `payment_status` is `paid` or
    /// `unpaid`, `status` is `open`, `complete` or `expired`.
    fn set_session(&self, operation: &str, status: &str, payment_status: &str, intent: &str) {
        self.requests.sessions.lock().unwrap().insert(
            format!("cs_test_{operation}"),
            json!({"id": format!("cs_test_{operation}"), "amount_total": 2000, "currency": "usd",
                   "livemode": false, "mode": "payment", "metadata": {"operation_id": operation},
                   "payment_intent": intent, "status": status, "payment_status": payment_status}),
        );
    }

    /// Makes Stripe answer that `charge` belongs to `intent`.
    fn set_charge(&self, charge: &str, intent: &str) {
        self.requests
            .charges
            .lock()
            .unwrap()
            .insert(charge.to_owned(), intent.to_owned());
    }

    /// Makes Stripe report what became of `intent`: its charge and refunded total, and disputes.
    fn set_intent_state(&self, intent: &str, refunded: Option<(&str, u64)>, disputes: Vec<Value>) {
        self.requests.intent_states.lock().unwrap().insert(
            intent.to_owned(),
            (
                refunded.map(|(charge, cents)| (charge.to_owned(), cents)),
                disputes,
            ),
        );
    }

    /// Makes Stripe answer that `intent` was created by this checkout's session.
    fn link(&self, intent: &str, operation: &str) {
        self.requests.intents.lock().unwrap().insert(
            intent.to_owned(),
            (format!("cs_test_{operation}"), operation.to_owned()),
        );
    }
}

async fn read_charge(
    State(requests): State<Arc<Requests>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let intent = requests.charges.lock().unwrap().get(&id).cloned();
    Json(json!({"id": id, "payment_intent": intent})).into_response()
}

async fn read_intent(
    State(requests): State<Arc<Requests>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let state = requests.intent_states.lock().unwrap().get(&id).cloned();
    let charge = state
        .and_then(|(charge, _)| charge)
        .map(|(charge, refunded)| json!({"id": charge, "amount_refunded": refunded}));
    Json(json!({"id": id, "latest_charge": charge})).into_response()
}

async fn list_disputes(
    State(requests): State<Arc<Requests>>,
    axum::extract::Query(query): axum::extract::Query<BTreeMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let data = requests
        .intent_states
        .lock()
        .unwrap()
        .get(&query["payment_intent"])
        .map(|(_, disputes)| disputes.clone())
        .unwrap_or_default();
    Json(json!({ "data": data })).into_response()
}

async fn read_session(
    State(requests): State<Arc<Requests>>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match requests.sessions.lock().unwrap().get(&id) {
        Some(session) => Json(session.clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn list_sessions(
    State(requests): State<Arc<Requests>>,
    axum::extract::Query(query): axum::extract::Query<BTreeMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Some(status) = *requests.lookup_status.lock().unwrap() {
        return status.into_response();
    }
    let data: Vec<Value> = requests
        .intents
        .lock()
        .unwrap()
        .get(&query["payment_intent"])
        .map(|(session, operation)| {
            json!({"id": session, "livemode": false, "metadata": {"operation_id": operation}})
        })
        .into_iter()
        .collect();
    Json(json!({ "data": data })).into_response()
}

async fn create_session(
    State(requests): State<Arc<Requests>>,
    headers: HeaderMap,
    Form(form): Form<BTreeMap<String, String>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let operation = form.get("metadata[operation_id]").unwrap().clone();
    assert_eq!(headers.get("idempotency-key").unwrap(), operation.as_str());
    assert!(headers.contains_key("authorization"));
    assert_eq!(form.get("mode").unwrap(), "payment");
    assert_eq!(
        form.get("line_items[0][price_data][currency]").unwrap(),
        "usd"
    );
    assert_eq!(form.get("line_items[0][quantity]").unwrap(), "1");
    assert_eq!(
        form.get("success_url").unwrap(),
        &format!("{ORIGIN}/app/funds?checkout={operation}")
    );
    assert_eq!(
        form.keys()
            .filter(|key| key.starts_with("metadata"))
            .count(),
        1
    );
    assert!(!form.keys().any(|key| key.contains("email")));
    requests.rows.lock().await.push(form);
    if matches!(requests.reply, Reply::Held)
        && requests
            .control
            .as_ref()
            .is_some_and(|control| control.is_blocked.load(Ordering::SeqCst))
    {
        let control = requests.control.as_ref().unwrap();
        control.entered.add_permits(1);
        control.release.acquire().await.unwrap().forget();
    }
    match requests.reply {
        Reply::Redirect => {
            return (
                StatusCode::TEMPORARY_REDIRECT,
                [("location", "/v1/checkout/sessions")],
            )
                .into_response();
        }
        Reply::Unavailable => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Reply::Large => return "x".repeat(65_537).into_response(),
        _ => {}
    }
    let mut value = json!({
        "id": format!("cs_test_{operation}"),
        "url": format!("https://checkout.stripe.com/c/pay/{operation}"),
        "livemode": false
    });
    if matches!(requests.reply, Reply::ForeignUrl) {
        value["url"] = json!("https://example.test/checkout");
    }
    if matches!(requests.reply, Reply::Live) {
        value["livemode"] = json!(true);
    }
    Json(value).into_response()
}

struct Fixture {
    admin: Connection,
    name: String,
    config: tokio_postgres::Config,
    root: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        let admin = Connection::open(
            &"host=127.0.0.1 port=55911 user=postgres dbname=postgres"
                .parse()
                .unwrap(),
            &PostgresTransport::PlaintextLoopbackOnly,
        )
        .await
        .unwrap();
        let token = df_customer::SecretToken::generate().unwrap().text();
        let name = format!("stripelock_{}", &token[..16]);
        admin
            .client
            .batch_execute(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .await
            .unwrap();
        let config = format!("host=127.0.0.1 port=55911 user=postgres dbname={name}")
            .parse()
            .unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/tmp/agents/STRIPELOCK")
            .join(&name);
        Self {
            admin,
            name,
            config,
            root,
        }
    }

    async fn connection(&self) -> Connection {
        Connection::open(&self.config, &PostgresTransport::PlaintextLoopbackOnly)
            .await
            .unwrap()
    }

    async fn checkout(&self, fake: &FakeStripe) -> Checkout {
        let accounts = PostgresAccountStore::open(
            self.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let mut connection = self.connection().await;
        crate::database::migrate(&mut connection).await.unwrap();
        crate::database::migrate(&mut connection).await.unwrap();
        connection
            .client
            .execute(
                "INSERT INTO accounts.account(\
                 account_id,email_normalized,email_display,email_verified_at_ms,status,\
                 credential_generation,created_at_ms\
                 ) VALUES($1,'stripelock@example.test','stripelock@example.test',1,'active',1,1) \
                 ON CONFLICT DO NOTHING",
                &[&&account().as_bytes()[..]],
            )
            .await
            .unwrap();
        let finance = Finance::new(connection, accounts).unwrap();
        Checkout::configured(
            Profile::Demo,
            self.connection().await,
            finance,
            Some(fake.settings()),
            ORIGIN,
            df_customer::Tunables::default().policy(df_customer::ThrottleScope::CheckoutPerAccount),
        )
        .await
        .unwrap()
    }

    async fn balance(&self) -> (i64, i64) {
        let connection = self.connection().await;
        let row = connection
            .client
            .query_one(
                "SELECT count(*),coalesce(sum(original_micro_dollars),0)::bigint \
                 FROM finance.funding_lot WHERE processor='stripe_test'",
                &[],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    }

    fn hosted_config(&self, fake: &FakeStripe) -> crate::config::Config {
        std::fs::create_dir_all(self.root.join("bundle")).unwrap();
        std::fs::write(
            self.root.join("bundle/index.html"),
            "<!doctype html><title>Stripe fixture</title>",
        )
        .unwrap();
        crate::runtime::write_adventure_pictures(&self.root.join("bundle"));
        let values = BTreeMap::from([
            ("DF_PROFILE", "development".to_owned()),
            ("DF_TRIAL_EMAIL_HMAC_KEY", "33".repeat(32)),
            ("DF_CAMPAIGN_IP_KEY", "11".repeat(32)),
            ("DF_CAMPAIGN_CODE_KEY", "22".repeat(32)),
            ("DF_GAMEPLAY_PUBLIC_URL", ORIGIN.to_owned()),
            ("DF_GAMEPLAY_DATABASE_TLS", "loopback-plaintext".to_owned()),
            (
                "DF_PORTAL_DATABASE_URL",
                format!(
                    "host=127.0.0.1 port=55911 user=postgres dbname={}",
                    self.name
                ),
            ),
            (
                "DF_PORTAL_MIGRATOR_DATABASE_URL",
                format!(
                    "host=127.0.0.1 port=55911 user=postgres dbname={}",
                    self.name
                ),
            ),
            (
                "DF_PORTAL_BUNDLE_DIR",
                self.root.join("bundle").to_string_lossy().into_owned(),
            ),
            (
                "DF_PORTAL_OUTBOX",
                self.root.join("outbox").to_string_lossy().into_owned(),
            ),
        ]);
        let mut config = crate::config::Config::parse(|key| {
            if key == "DF_CUSTOMER_PRICES" {
                Some(
                    crate::database::approved_test_catalog()
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                values.get(key).cloned()
            }
        })
        .unwrap();
        config.stripe = Some(fake.settings());
        config
    }

    async fn finish(self) {
        assert!(
            self.name.starts_with("stripelock_")
                && self
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        );
        self.admin
            .client
            .batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await
            .unwrap();
        if self.root.exists() {
            let root = self.root.canonicalize().unwrap();
            let permitted = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../artifacts/tmp/agents/STRIPELOCK")
                .canonicalize()
                .unwrap();
            assert!(root.starts_with(permitted));
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

async fn with_fixture(test: impl for<'a> AsyncFnOnce(&'a Fixture, &'a FakeStripe)) {
    let fixture = Fixture::new().await;
    let fake = FakeStripe::new().await;
    let outcome = std::panic::AssertUnwindSafe(test(&fixture, &fake))
        .catch_unwind()
        .await;
    fake.task.abort();
    fixture.finish().await;
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}

/// A receipt of a live (not test-mode) Stripe checkout whose operation is `[tag; 16]`, so that a
/// live payment for it has its mode on record.
async fn live_receipt(fixture: &Fixture, tag: u8) {
    fixture
        .connection()
        .await
        .client
        .execute(
            "INSERT INTO hosted.stripe_checkout(\
             operation_id,account_id,request_id,amount_cents,currency,is_test_mode\
             ) VALUES($1,$2,$3,2000,'usd',false)",
            &[
                &&[tag; 16][..],
                &&account().as_bytes()[..],
                &&[tag.wrapping_add(100); 16][..],
            ],
        )
        .await
        .unwrap();
}

/// A fresh database that no migration has touched.
async fn with_fixture_unmigrated(test: impl for<'a> AsyncFnOnce(&'a Fixture)) {
    let fixture = Fixture::new().await;
    let outcome = std::panic::AssertUnwindSafe(test(&fixture))
        .catch_unwind()
        .await;
    fixture.finish().await;
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}

/// Files of the migration directories that no hosted-stack ledger owns, by path below `crates/`:
/// the local demo, story-memory vector search, and stores with their own installers.
/// A new file must be in a ledger registry or this list, or the fresh-database regression fails.
const NOT_HOSTED_FILES: [&str; 8] = [
    "df-persistence/migrations/0002_local_room_reclaim.sql",
    "df-persistence/migrations/0004_story_memory_vector.sql",
    "df-persistence/migrations/0007_processor_records.sql",
    "df-persistence/migrations/0019_story_memory_scope.sql",
    "df-persistence/migrations/0027_support_inbox.sql",
    "df-persistence/migrations/0028_save_points.sql",
    "df-persistence/migrations/0033_session_shares.sql",
    "df-persistence/migrations/0034_support_triage.sql",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ledger {
    Hosted,
    Media,
    Imagery,
    Accounts,
}

/// Every `*.sql` anywhere under a crate whose path has a `migrations` component (the gate's rule):
/// path below `crates/`, number, text.
fn migration_files() -> Vec<(String, i32, String)> {
    fn collect(
        directory: &std::path::Path,
        label: &str,
        in_migrations: bool,
        found: &mut Vec<(String, i32, String)>,
    ) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let label = format!("{label}/{name}");
            if path.is_dir() {
                if name != "target" && name != ".git" {
                    collect(&path, &label, in_migrations || name == "migrations", found);
                }
            } else if in_migrations && name.ends_with(".sql") {
                let number = name.split('_').next().unwrap().parse().unwrap();
                found.push((label, number, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")).unwrap() {
        let crate_directory = entry.unwrap().path();
        if crate_directory.is_dir() {
            let label = crate_directory
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            collect(&crate_directory, &label, false, &mut found);
        }
    }
    found
}

/// The ledgers whose registry holds this file: an entry with the same number and the same text.
/// Each ledger is read from its owner's registry. Hosted entries that only start the media or
/// imagery installer are delegations, not hosted records. Ownership is by file, not by number: two
/// files may share a number across ledgers.
fn owning_ledgers(number: i32, sql: &str) -> Vec<Ledger> {
    let holds = |registry: &[(i32, &str)]| {
        registry
            .iter()
            .any(|(entry_number, entry_sql)| *entry_number == number && *entry_sql == sql)
    };
    let delegated = (10..=14).contains(&number) || (38..=53).contains(&number) || number == 55;
    let mut owners = Vec::new();
    if holds(df_persistence::media_catalog::media_ledger_migrations()) {
        owners.push(Ledger::Media);
    }
    if holds(df_persistence::imagery_migrations::imagery_ledger_migrations()) {
        owners.push(Ledger::Imagery);
    }
    if !delegated && holds(crate::database::MIGRATIONS) {
        owners.push(Ledger::Hosted);
    }
    if holds(df_persistence::account_store::account_migrations()) {
        owners.push(Ledger::Accounts);
    }
    owners
}

/// Asserts each file is owned by exactly one ledger or is in the not-hosted list, every registry
/// entry has its file, and returns the numbers one ledger's own files must have recorded.
fn expected_ledger_versions(ledger: Ledger) -> Vec<i32> {
    let files = migration_files();
    for (name, number, sql) in &files {
        let owners = owning_ledgers(*number, sql);
        if NOT_HOSTED_FILES.contains(&name.as_str()) {
            assert!(
                owners.is_empty(),
                "{name} is listed as not hosted but is owned"
            );
        } else {
            assert_eq!(
                owners.len(),
                1,
                "{name} must be owned by exactly one ledger"
            );
        }
    }
    let has_file = |number: i32, sql: &str| {
        files
            .iter()
            .any(|(_, file_number, file_sql)| *file_number == number && file_sql == sql)
    };
    for (number, sql) in crate::database::MIGRATIONS {
        assert!(has_file(*number, sql), "hosted entry {number} has no file");
    }
    for (name, registry) in [
        (
            "account",
            df_persistence::account_store::account_migrations(),
        ),
        (
            "media",
            df_persistence::media_catalog::media_ledger_migrations(),
        ),
        (
            "imagery",
            df_persistence::imagery_migrations::imagery_ledger_migrations(),
        ),
    ] {
        for (number, sql) in registry {
            assert!(has_file(*number, sql), "{name} entry {number} has no file");
        }
    }
    let mut versions: Vec<i32> = files
        .iter()
        .filter(|(_, number, sql)| owning_ledgers(*number, sql) == [ledger])
        .map(|(_, number, _)| *number)
        .collect();
    versions.sort_unstable();
    versions
}

async fn ledger_versions(connection: &Connection, query: &str) -> Vec<i32> {
    let mut versions: Vec<i32> = connection
        .client
        .query(query, &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    versions.sort_unstable();
    versions
}

/// #1952: a fresh hosted database has no `df_local_demo` schema and must still migrate to
/// head.
/// Asserts every migration ledger of a fresh hosted database holds exactly the files its own
/// registry owns, and the demo schema is absent.
async fn assert_ledgers_at_head(connection: &Connection) {
    let demo_schema: bool = connection
        .client
        .query_one("SELECT to_regnamespace('df_local_demo') IS NOT NULL", &[])
        .await
        .unwrap()
        .get(0);
    assert!(!demo_schema, "the demo schema must stay absent");
    for (ledger, query) in [
        (Ledger::Hosted, "SELECT number FROM hosted.migration"),
        (Ledger::Media, "SELECT version FROM media.schema_migration"),
        (
            Ledger::Imagery,
            "SELECT version FROM imagery.schema_migration",
        ),
        (
            Ledger::Accounts,
            "SELECT version FROM accounts.schema_migration",
        ),
    ] {
        assert_eq!(
            ledger_versions(connection, query).await,
            expected_ledger_versions(ledger),
            "{ledger:?} ledger"
        );
    }
    let installed: bool = connection
        .client
        .query_one(
            "SELECT to_regprocedure('imagery.lock_hosted_authority_evidence(\
             bytea,bytea,bytea,bytea,bytea,bytea,bytea)') IS NOT NULL",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(installed, "0052 must install the hosted authority function");
    let unproven: i16 = connection
        .client
        .query_one(
            "SELECT imagery.lock_hosted_authority_evidence(\
             $1::bytea,$1::bytea,$1::bytea,$1::bytea,$1::bytea,$1::bytea,$2::bytea)",
            &[&vec![1_u8; 16], &vec![1_u8; 32]],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(unproven, 0, "a call on a fresh hosted database is unproven");
}

/// Hosted startup's configuration (`Config::parse`) with the given variables added.
fn startup_config(extra: &[(&str, String)]) -> crate::config::Config {
    let mut environment: std::collections::HashMap<&str, String> = [
        ("DF_PROFILE", "development".to_owned()),
        ("DF_GAMEPLAY_PUBLIC_URL", "http://127.0.0.1:8099".to_owned()),
        (
            "DF_PORTAL_DATABASE_URL",
            "host=127.0.0.1 port=55911 user=postgres dbname=stripelock".to_owned(),
        ),
        ("DF_GAMEPLAY_DATABASE_TLS", "loopback-plaintext".to_owned()),
        (
            "DF_PORTAL_BUNDLE_DIR",
            "artifacts/build/account-app-web".to_owned(),
        ),
        ("DF_TRIAL_EMAIL_HMAC_KEY", "33".repeat(32)),
        ("DF_CAMPAIGN_IP_KEY", "11".repeat(32)),
        ("DF_CAMPAIGN_CODE_KEY", "22".repeat(32)),
    ]
    .into_iter()
    .collect();
    environment.extend(extra.iter().map(|(key, value)| (*key, value.clone())));
    crate::config::Config::parse(|key| environment.get(key).cloned()).unwrap()
}

/// The customer price catalog as hosted startup resolves it. The portal config is relocated to a
/// directory that holds no catalog, so the file is found only through `DF_CUSTOMER_PRICES`.
fn startup_customer_prices() -> PathBuf {
    let content = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content");
    startup_config(&[
        ("DF_PORTAL_CONFIG", "/relocated/portal.json".to_owned()),
        (
            "DF_CUSTOMER_PRICES",
            content.join("customer-prices.json").display().to_string(),
        ),
    ])
    .customer_prices
}

#[test]
fn the_fixture_finds_the_price_catalog_the_way_startup_does() {
    let content = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content");
    assert!(startup_customer_prices().is_file());
    let beside = startup_config(&[(
        "DF_PORTAL_CONFIG",
        content.join("portal.json").display().to_string(),
    )]);
    assert_eq!(beside.customer_prices, content.join("customer-prices.json"));
    assert_eq!(
        startup_config(&[("DF_PORTAL_CONFIG", "/relocated/portal.json".to_owned())])
            .customer_prices,
        PathBuf::from("/relocated/customer-prices.json"),
        "without DF_CUSTOMER_PRICES the catalog follows the portal config"
    );
}

/// Runs as the `postgres` superuser: the deploy role cannot yet run the role-creating migration
/// (#1826).
#[tokio::test]
async fn fresh_database_migrates_to_head_without_the_local_demo_schema() {
    with_fixture(async |fixture, _fake| {
        let start = fixture.connection().await;
        let schemas: Vec<String> = start
            .client
            .query(
                "SELECT nspname FROM pg_namespace WHERE nspname <> 'public' \
                 AND nspname <> 'information_schema' AND left(nspname, 3) <> 'pg_' \
                 ORDER BY nspname",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        assert!(
            schemas.is_empty(),
            "a template0 database starts with schemas {schemas:?}"
        );
        drop(start);
        let _accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap();
        let mut connection = fixture.connection().await;
        let prices = startup_customer_prices();
        crate::database::migrate_with_prices(&mut connection, &prices)
            .await
            .unwrap();
        assert_ledgers_at_head(&connection).await;
        crate::database::migrate_with_prices(&mut connection, &prices)
            .await
            .unwrap();
        assert_ledgers_at_head(&connection).await;
    })
    .await;
}

use df_persistence::imagery_identity::{
    AuthorityEvidence, BindOutcome, HostRunBinding, HostSeatBinding, HostedAuthorityCheck,
    IdentityError, bind_host_run, bind_host_seat, lock_hosted_authority_evidence,
};

const DEMO_SCHEMA: &str = "CREATE SCHEMA df_local_demo";
const DEMO_GRANTS_TABLE: &str = "CREATE TABLE df_local_demo.grants (credential bytea PRIMARY KEY, \
    tenant_id bytea NOT NULL, principal_id bytea NOT NULL, campaign_id bytea NOT NULL, \
    effective_role bytea NOT NULL, access_revision bytea NOT NULL, session_id bytea NOT NULL, \
    active boolean NOT NULL, expires_at timestamptz NOT NULL)";
const GRANT_USAGE: &str = "GRANT USAGE ON SCHEMA df_local_demo TO df_runtime_definer";
const GRANT_SELECT: &str = "GRANT SELECT ON df_local_demo.grants TO df_runtime_definer";
const GRANT_UPDATE: &str = "GRANT UPDATE(active) ON df_local_demo.grants TO df_runtime_definer";

fn authority_id(byte: u8) -> [u8; 16] {
    [byte; 16]
}

/// The run and seat bindings a bound hosted seat has in these tests.
fn authority_bindings(gameplay_member: [u8; 16]) -> (HostRunBinding, HostSeatBinding) {
    let run = HostRunBinding {
        tenant: authority_id(0x51),
        campaign: authority_id(0x52),
        hosted_session: authority_id(0x53),
        gameplay_tenant: authority_id(0x31),
        gameplay_session: authority_id(0x54),
        run: authority_id(0x55),
        fence: authority_id(0x56),
    };
    let seat = HostSeatBinding {
        tenant: run.tenant,
        campaign: run.campaign,
        hosted_session: run.hosted_session,
        account: authority_id(0x61),
        member: authority_id(0x62),
        gameplay_member,
        run: run.run,
        gameplay_session: run.gameplay_session,
        generation: authority_id(1),
        active: true,
    };
    (run, seat)
}

/// Inserts the rows the bindings refer to: account, web session, campaign, member, table session
/// and gameplay session.
async fn seed_authority_rows(
    client: &tokio_postgres::Client,
    run: &HostRunBinding,
    seat: &HostSeatBinding,
) {
    let web_session = authority_id(0x81);
    let feed_epoch = authority_id(0x83);
    let rows: [(&str, &[&(dyn tokio_postgres::types::ToSql + Sync)]); 6] = [
        (
            "INSERT INTO accounts.account (account_id,email_normalized,email_display,status,\
             credential_generation,created_at_ms) \
             VALUES ($1::bytea,'seat@example.invalid','seat@example.invalid','active',1,0)",
            &[&seat.account.as_slice()],
        ),
        (
            "INSERT INTO accounts.web_session (session_id,token_digest,account_id,\
             credential_generation,created_at_ms,last_seen_at_ms,absolute_expires_at_ms,\
             csrf_secret,device_label) VALUES ($1::bytea,$2::bytea,$3::bytea,1,0,0,\
             4102444800000,$2::bytea,'phone')",
            &[
                &web_session.as_slice(),
                &[0x82_u8; 32].as_slice(),
                &seat.account.as_slice(),
            ],
        ),
        (
            "INSERT INTO campaigns.campaign (campaign_id,tenant_id,owner_account_id,name,\
             seat_count,status,feed_epoch,created_at_ms) \
             VALUES ($1::bytea,$2::bytea,$3::bytea,'Authority fixture',2,'active',$4::bytea,0)",
            &[
                &run.campaign.as_slice(),
                &run.tenant.as_slice(),
                &seat.account.as_slice(),
                &feed_epoch.as_slice(),
            ],
        ),
        (
            "INSERT INTO campaigns.campaign_member (member_id,campaign_id,account_id,role,\
             holds_seat,status,joined_at_ms) \
             VALUES ($1::bytea,$2::bytea,$3::bytea,'host',true,'active',0)",
            &[
                &seat.member.as_slice(),
                &seat.campaign.as_slice(),
                &seat.account.as_slice(),
            ],
        ),
        (
            "INSERT INTO df_runtime.table_sessions \
             VALUES ($1::bytea,$2::bytea,$3::bytea,'active',clock_timestamp(),NULL)",
            &[
                &run.tenant.as_slice(),
                &run.campaign.as_slice(),
                &run.hosted_session.as_slice(),
            ],
        ),
        (
            "INSERT INTO df_game.sessions VALUES \
             ($1::bytea,$2::bytea,$3::bytea,1,0,$4::bytea,clock_timestamp()+interval '1 hour')",
            &[
                &run.gameplay_tenant.as_slice(),
                &run.gameplay_session.as_slice(),
                &run.run.as_slice(),
                &run.fence.as_slice(),
            ],
        ),
    ];
    for (sql, parameters) in rows {
        client.execute(sql, parameters).await.unwrap();
    }
}

/// A database migrated by the hosted migrator (the startup path), then given the rows a bound
/// hosted seat needs and the run and seat bindings. Returns the check that matches those rows.
async fn seat_bound_on_hosted_database(
    connection: &mut Connection,
    gameplay_member: [u8; 16],
) -> HostedAuthorityCheck {
    const NOW_MS: i64 = 1_700_000_000_000;
    crate::database::migrate_with_prices(connection, &startup_customer_prices())
        .await
        .unwrap();
    let (run, seat) = authority_bindings(gameplay_member);
    seed_authority_rows(&connection.client, &run, &seat).await;
    let transaction = connection.client.transaction().await.unwrap();
    assert_eq!(
        bind_host_run(&transaction, &run, NOW_MS).await,
        Ok(BindOutcome::Accepted)
    );
    assert_eq!(
        bind_host_seat(&transaction, &seat, NOW_MS).await,
        Ok(BindOutcome::Accepted)
    );
    transaction.commit().await.unwrap();
    HostedAuthorityCheck {
        tenant: run.tenant,
        campaign: run.campaign,
        hosted_session: run.hosted_session,
        member: seat.member,
        generation: seat.generation,
        web_session: authority_id(0x81),
        gameplay_credential: [0x91; 32],
    }
}

/// The hosted authority answer on a seat-bound hosted database after `setup` statements ran as the
/// superuser; `matching_grant` also inserts the demo grant the bound credential needs.
async fn hosted_authority_after(
    setup: &[&str],
    matching_grant: bool,
) -> Result<AuthorityEvidence, IdentityError> {
    let gameplay_member = authority_id(0x63);
    let mut outcome = None;
    with_fixture(async |fixture, _fake| {
        let _accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap();
        let mut connection = fixture.connection().await;
        let check = seat_bound_on_hosted_database(&mut connection, gameplay_member).await;
        for statement in setup {
            connection.client.batch_execute(statement).await.unwrap();
        }
        if matching_grant {
            connection
                .client
                .execute(
                    "INSERT INTO df_local_demo.grants VALUES ($1::bytea,$2::bytea,$3::bytea,\
                     $4::bytea,$5::bytea,$6::bytea,$7::bytea,true,\
                     clock_timestamp()+interval '1 hour')",
                    &[
                        &[0x91_u8; 32].as_slice(),
                        &authority_id(0x31).as_slice(),
                        &gameplay_member.as_slice(),
                        &authority_id(0x32).as_slice(),
                        &b"player".as_slice(),
                        &authority_id(1).as_slice(),
                        &authority_id(0x54).as_slice(),
                    ],
                )
                .await
                .unwrap();
        }
        let transaction = connection.client.transaction().await.unwrap();
        outcome = Some(lock_hosted_authority_evidence(&transaction, &check).await);
        transaction.commit().await.unwrap();
    })
    .await;
    outcome.unwrap()
}

/// #1952 through the startup path: each test gives the seat-bound hosted database a different set
/// of what the demo grants lookup needs. Anything missing is `Unproven`, never an error.
#[tokio::test]
async fn hosted_authority_is_unproven_without_the_demo_schema() {
    assert_eq!(
        hosted_authority_after(&[], false).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_unproven_with_the_demo_schema_but_no_grants_table() {
    assert_eq!(
        hosted_authority_after(&[DEMO_SCHEMA], false).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_unproven_when_the_definer_has_no_privilege_on_the_grants_table() {
    assert_eq!(
        hosted_authority_after(&[DEMO_SCHEMA, DEMO_GRANTS_TABLE], false).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_unproven_with_table_select_but_no_schema_usage() {
    assert_eq!(
        hosted_authority_after(&[DEMO_SCHEMA, DEMO_GRANTS_TABLE, GRANT_SELECT], false).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_unproven_when_only_table_select_is_withheld() {
    // Schema USAGE, UPDATE(active) and a matching grant row all exist: without the SELECT check the
    // call would reach the row lock and answer Current or fail on the missing privilege.
    let setup = [DEMO_SCHEMA, DEMO_GRANTS_TABLE, GRANT_USAGE, GRANT_UPDATE];
    assert_eq!(
        hosted_authority_after(&setup, true).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_unproven_with_usage_and_select_but_no_update_on_active() {
    let setup = [DEMO_SCHEMA, DEMO_GRANTS_TABLE, GRANT_USAGE, GRANT_SELECT];
    assert_eq!(
        hosted_authority_after(&setup, true).await,
        Ok(AuthorityEvidence::Unproven)
    );
}

#[tokio::test]
async fn hosted_authority_is_current_with_every_privilege_and_a_matching_grant() {
    let setup = [
        DEMO_SCHEMA,
        DEMO_GRANTS_TABLE,
        GRANT_USAGE,
        GRANT_SELECT,
        GRANT_UPDATE,
    ];
    assert_eq!(
        hosted_authority_after(&setup, true).await,
        Ok(AuthorityEvidence::Current)
    );
}

async fn with_controlled_fixture(test: impl for<'a> AsyncFnOnce(&'a Fixture, &'a FakeStripe)) {
    let fixture = Fixture::new().await;
    let fake = FakeStripe::controlled().await;
    let outcome = std::panic::AssertUnwindSafe(test(&fixture, &fake))
        .catch_unwind()
        .await;
    fake.task.abort();
    fixture.finish().await;
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}

fn event(operation: &str, id: &str) -> Value {
    json!({"id":id,"type":"checkout.session.completed","data":{"object":{
        "id":format!("cs_test_{operation}"),"payment_status":"paid","amount_total":2000,
        "currency":"usd","livemode":false,"mode":"payment","metadata":{"operation_id":operation}
    }}})
}

async fn deliver(app: &Router, event: &Value, secret: &str) -> StatusCode {
    let body = event.to_string();
    let timestamp = df_customer::Clock::now_ms(&df_customer::SystemClock) / 1000;
    let signed = webhook::signature(secret, body.as_bytes(), timestamp);
    app.clone()
        .oneshot(
            Request::post("/app/api/payments/stripe/webhook")
                .header("stripe-signature", signed)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn paid_webhooks_credit_once_across_replays_duplicate_events_and_restart() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[12; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Pending
        );
        assert_eq!(fixture.balance().await, (0, 0));
        assert!(matches!(
            checkout
                .status(AccountId::from_bytes(&[52; 16]).unwrap(), id)
                .await,
            Err(PortError::NotFound)
        ));
        assert!(matches!(
            checkout.complete(account(), id).await,
            Err(PortError::Unavailable)
        ));
        assert_eq!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[12; 16]).unwrap(),
                    None
                )
                .await
                .unwrap(),
            created
        );
        assert!(matches!(
            checkout
                .create(
                    account(),
                    1000,
                    OperationId::from_bytes(&[12; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Forbidden)
        ));
        assert!(matches!(
            checkout
                .create(
                    account(),
                    1,
                    OperationId::from_bytes(&[13; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Forbidden)
        ));
        let requests = fake.requests.rows.lock().await;
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]
                .get("line_items[0][price_data][unit_amount]")
                .unwrap(),
            "2000"
        );
        drop(requests);
        let hosted = crate::Hosted::open(fixture.hosted_config(fake))
            .await
            .unwrap();
        let app = hosted.router();
        let returning = app
            .clone()
            .oneshot(
                Request::get(format!("/app/funds?checkout={}", created.checkout_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(returning.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            returning.headers().get("location").unwrap(),
            format!("/app/credit/return?checkout={}", created.checkout_id).as_str()
        );
        assert_eq!(fixture.balance().await, (0, 0));
        let paid = event(&created.checkout_id, "evt_stripelock_paid");
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        assert_eq!(
            deliver(
                &app,
                &event(&created.checkout_id, "evt_stripelock_duplicate"),
                SECRET
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Paid
        );
        drop(app);
        hosted.shutdown().await;
        drop(checkout);
        let reopened = fixture.checkout(fake).await;
        assert_eq!(
            reopened.status(account(), id).await.unwrap().status,
            CheckoutStatus::Paid
        );
        assert_eq!(
            deliver(&router(reopened), &paid, SECRET).await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn bad_signatures_and_wrong_receipt_fields_never_credit() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[14; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let app = router(checkout.clone());
        let paid = event(&created.checkout_id, "evt_stripelock_refused");
        assert_eq!(
            deliver(&app, &paid, "whsec_wrong_fixture").await,
            StatusCode::BAD_REQUEST
        );
        for (field, value) in [
            ("amount_total", json!(1999)),
            ("currency", json!("eur")),
            ("livemode", json!(true)),
            ("id", json!("cs_test_other")),
            ("mode", json!("subscription")),
        ] {
            let mut wrong = paid.clone();
            wrong["data"]["object"][field] = value;
            assert_eq!(
                deliver(&app, &wrong, SECRET).await,
                StatusCode::BAD_REQUEST,
                "{field}"
            );
        }
        let mut unpaid = paid.clone();
        unpaid["data"]["object"]["payment_status"] = json!("unpaid");
        assert_eq!(deliver(&app, &unpaid, SECRET).await, StatusCode::OK);
        assert_eq!(
            deliver(
                &app,
                &json!({"id":"evt_unknown","type":"unhandled.fixture","data":{}}),
                SECRET
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (0, 0));
        let row = fixture
            .connection()
            .await
            .client
            .query_one("SELECT count(*) FROM hosted.stripe_event", &[])
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 0);
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn finance_commit_before_receipt_acknowledgement_is_repaired_without_second_credit() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[15; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        checkout
            .finance
            .stripe_purchase(
                account(),
                2000,
                &created.checkout_id,
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Pending
        );
        assert_eq!(
            deliver(
                &router(checkout.clone()),
                &event(&created.checkout_id, "evt_stripelock_recovery"),
                SECRET
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Paid
        );
    })
    .await;
}

#[test]
fn stripe_keys_require_a_pair_and_explicit_live_opt_in() {
    for profile in ["demo", "production"] {
        let values = BTreeMap::from([
            ("DF_PROFILE", profile),
            ("DF_STRIPE_SECRET_KEY", "sk_live_fixture"),
            ("DF_STRIPE_WEBHOOK_SECRET", SECRET),
        ]);
        assert!(matches!(
            crate::config::Config::parse(|key| values.get(key).map(|value| (*value).to_owned())),
            Err(crate::config::ConfigError::Invalid("DF_STRIPE_SECRET_KEY"))
        ));
    }
    assert!(matches!(
        Settings::parse(
            &|key| (key == "DF_STRIPE_SECRET_KEY").then(|| "sk_test_fixture".to_owned())
        ),
        Err(crate::config::ConfigError::Missing(_))
    ));
    let live = Settings::parse(&|key| match key {
        "DF_STRIPE_SECRET_KEY" => Some("sk_live_fixture".to_owned()),
        "DF_STRIPE_WEBHOOK_SECRET" => Some(SECRET.to_owned()),
        "DF_STRIPE_LIVE" => Some("true".to_owned()),
        _ => None,
    })
    .unwrap()
    .unwrap();
    assert!(!live.is_test_mode);
}

#[tokio::test]
async fn stripe_session_requests_never_follow_redirects_retry_or_accept_unsafe_responses() {
    for reply in [
        Reply::Redirect,
        Reply::Unavailable,
        Reply::ForeignUrl,
        Reply::Live,
        Reply::Large,
    ] {
        let fake = FakeStripe::with_reply(reply).await;
        let provider = provider::Provider::new(fake.settings(), ORIGIN).unwrap();
        let result = provider
            .create("00112233445566778899aabbccddeeff", 2000)
            .await;
        assert!(matches!(
            result,
            Err(provider::Error::Rejected
                | provider::Error::Response
                | provider::Error::Unavailable)
        ));
        assert_eq!(fake.requests.rows.lock().await.len(), 1);
    }
}

#[tokio::test]
async fn concurrent_deliveries_and_an_event_rebound_to_another_operation_cannot_double_credit() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let first = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[16; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let second = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[17; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let other_instance = fixture.checkout(fake).await;
        let first_app = router(checkout);
        let second_app = router(other_instance);
        let original = event(&first.checkout_id, "evt_stripelock_concurrent");
        let duplicate = event(&first.checkout_id, "evt_stripelock_concurrent_duplicate");
        let results = tokio::join!(
            deliver(&first_app, &original, SECRET),
            deliver(&second_app, &duplicate, SECRET)
        );
        assert_eq!(results, (StatusCode::OK, StatusCode::OK));
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        assert_eq!(
            deliver(
                &second_app,
                &event(&second.checkout_id, "evt_stripelock_concurrent"),
                SECRET
            )
            .await,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn uncertain_creation_older_than_the_processor_idempotency_window_is_never_redispatched() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[18; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let connection = fixture.connection().await;
        connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET stripe_session_id=NULL,redirect_url=NULL,\
                 created_at=clock_timestamp()-interval '24 hours'",
                &[],
            )
            .await
            .unwrap();
        assert!(matches!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[18; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::CheckoutEnded
            ))
        ));
        assert_eq!(fake.requests.rows.lock().await.len(), 1);
        // The customer never got a page, so the attempt ended rather than staying unknown.
        assert_eq!(
            checkout
                .status(
                    account(),
                    CheckoutId::from_hex(&created.checkout_id).unwrap()
                )
                .await
                .unwrap()
                .status,
            CheckoutStatus::Expired
        );
    })
    .await;
}

/// Publishes a proposed-pilot price version that is in effect now (it supersedes the approved one).
pub(super) async fn publish_proposed_version(connection: &mut Connection) {
    let version = df_commerce::price_schedule::PriceVersion {
        id: df_commerce::finance_ids::PriceVersionId::from_hex("c0572026113000010000000000000002")
            .unwrap(),
        label: "proposed-pilot".to_owned(),
        currency: df_commerce::ledger::CurrencyTag::USD,
        platform_rate_micro_dollars_per_hour: 0,
        markup_numerator: 1,
        markup_denominator: 1,
        tariff: Vec::new(),
        proposed_pilot: true,
    };
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    df_finance::host_funding::publish_host_price_version(
        &mut connection.client,
        &version,
        df_finance::host_funding::HostPrices {
            story_micro_dollars: 3_000_000,
            immersive_micro_dollars: 8_000_000,
            cinematic_micro_dollars: 20_000_000,
        },
        now_ms,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_new_purchase_waits_for_an_approved_price_version_but_an_issued_checkout_still_replays() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let operation = OperationId::from_bytes(&[41; 16]).unwrap();
        let issued = checkout
            .create(account(), 2000, operation, None)
            .await
            .unwrap();
        assert!(!checkout.offers().methods.is_empty());
        publish_proposed_version(&mut fixture.connection().await).await;
        let new_purchase = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[42; 16]).unwrap(),
                None,
            )
            .await;
        assert!(matches!(new_purchase, Err(PortError::Forbidden)));
        // Checkout is reported unavailable: no method is offered while the version is unapproved.
        assert!(checkout.offers().methods.is_empty());
        // The checkout already issued replays.
        let replay = checkout
            .create(account(), 2000, operation, None)
            .await
            .unwrap();
        assert_eq!(replay.checkout_id, issued.checkout_id);
    })
    .await;
}

#[tokio::test]
async fn an_interrupted_checkout_is_recovered_after_the_price_version_turns_proposed() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let operation = OperationId::from_bytes(&[51; 16]).unwrap();
        let first = checkout
            .create(account(), 2000, operation, None)
            .await
            .unwrap();
        // The provider's answer was lost: the receipt exists, its page was never stored.
        let mut connection = fixture.connection().await;
        connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET stripe_session_id=NULL, redirect_url=NULL",
                &[],
            )
            .await
            .unwrap();
        publish_proposed_version(&mut connection).await;
        let recovered = checkout
            .create(account(), 2000, operation, None)
            .await
            .unwrap();
        assert_eq!(recovered.checkout_id, first.checkout_id);
        assert!(!recovered.redirect_url.is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_proposed_version_taking_effect_mid_request_admits_no_receipt() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        publish_proposed_version(&mut fixture.connection().await).await;
        // Straight to the adapter, past the checkout's own read: the receipt transaction refuses.
        let request = OperationId::from_bytes(&[52; 16]).unwrap();
        let refused = checkout.processors[0]
            .create(account(), 2000, request, &checkout.creation_limit)
            .await;
        assert_eq!(refused, Err(PortError::Forbidden));
        let connection = fixture.connection().await;
        let receipts: i64 = connection
            .client
            .query_one("SELECT count(*) FROM hosted.stripe_checkout", &[])
            .await
            .unwrap()
            .get(0);
        let claims: i64 = connection
            .client
            .query_one("SELECT count(*) FROM hosted.checkout_provider", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!((receipts, claims), (0, 0));
    })
    .await;
}

#[tokio::test]
async fn slow_stripe_creation_does_not_block_status_or_webhook_credit() {
    with_controlled_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let existing = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[31; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        fake.control().is_blocked.store(true, Ordering::SeqCst);
        let creating = {
            let checkout = checkout.clone();
            tokio::spawn(async move {
                checkout
                    .create(
                        account(),
                        2000,
                        OperationId::from_bytes(&[32; 16]).unwrap(),
                        None,
                    )
                    .await
            })
        };
        fake.control().entered.acquire().await.unwrap().forget();

        let app = router(checkout.clone());
        let status_id = CheckoutId::from_hex(&existing.checkout_id).unwrap();
        let credit_event = event(&existing.checkout_id, "evt_stripelock_unblocked");
        let unrelated = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                checkout.status(account(), status_id),
                deliver(&app, &credit_event, SECRET)
            )
        })
        .await;
        fake.control().release.add_permits(1);
        assert!(creating.await.unwrap().is_ok());
        let (status, webhook) = unrelated.expect("status and webhook must not wait for Stripe");
        assert_eq!(status.unwrap().amount_cents, 2000);
        assert_eq!(webhook, StatusCode::OK);
        assert_eq!(
            checkout.status(account(), status_id).await.unwrap().status,
            CheckoutStatus::Paid
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
    })
    .await;
}

#[tokio::test]
async fn concurrent_same_operation_refuses_second_dispatch_as_busy() {
    with_controlled_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        fake.control().is_blocked.store(true, Ordering::SeqCst);
        let request = OperationId::from_bytes(&[33; 16]).unwrap();
        let first = {
            let checkout = checkout.clone();
            tokio::spawn(async move { checkout.create(account(), 2000, request, None).await })
        };
        fake.control().entered.acquire().await.unwrap().forget();

        assert!(matches!(
            checkout.create(account(), 2000, request, None).await,
            Err(PortError::Busy)
        ));
        fake.control().release.add_permits(1);
        assert!(first.await.unwrap().is_ok());
        assert_eq!(fake.requests.rows.lock().await.len(), 1);
    })
    .await;
}

#[tokio::test]
async fn per_account_pending_create_limit_refuses_then_admits_after_release() {
    with_controlled_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        fake.control().is_blocked.store(true, Ordering::SeqCst);
        let mut first = {
            let checkout = checkout.clone();
            tokio::spawn(async move {
                checkout
                    .create(
                        account(),
                        2000,
                        OperationId::from_bytes(&[34; 16]).unwrap(),
                        None,
                    )
                    .await
            })
        };
        let mut second = {
            let checkout = checkout.clone();
            tokio::spawn(async move {
                checkout
                    .create(
                        account(),
                        2000,
                        OperationId::from_bytes(&[35; 16]).unwrap(),
                        None,
                    )
                    .await
            })
        };
        fake.control()
            .entered
            .acquire_many(2)
            .await
            .unwrap()
            .forget();
        assert!(matches!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[36; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Throttled)
        ));

        fake.control().release.add_permits(1);
        let first_finished = tokio::select! {
            result = &mut first => {
                assert!(result.unwrap().is_ok());
                true
            }
            result = &mut second => {
                assert!(result.unwrap().is_ok());
                false
            }
        };
        let third = {
            let checkout = checkout.clone();
            tokio::spawn(async move {
                checkout
                    .create(
                        account(),
                        2000,
                        OperationId::from_bytes(&[37; 16]).unwrap(),
                        None,
                    )
                    .await
            })
        };
        fake.control().entered.acquire().await.unwrap().forget();
        fake.control().release.add_permits(2);
        if first_finished {
            assert!(second.await.unwrap().is_ok());
        } else {
            assert!(first.await.unwrap().is_ok());
        }
        assert!(third.await.unwrap().is_ok());
        assert_eq!(fake.requests.rows.lock().await.len(), 3);
        assert_eq!(fixture.balance().await, (0, 0));
    })
    .await;
}

#[tokio::test]
async fn checkout_creation_is_limited_per_account_before_the_processor_is_called() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let limit = df_customer::Tunables::default()
            .policy(df_customer::ThrottleScope::CheckoutPerAccount)
            .limit;
        for index in 0..limit {
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[100 + u8::try_from(index).unwrap(); 16]).unwrap(),
                    None,
                )
                .await
                .unwrap();
        }
        assert!(matches!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[99; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Throttled)
        ));
        assert_eq!(fake.requests.rows.lock().await.len(), limit as usize);
    })
    .await;
}

#[tokio::test]
async fn seeded_accounts_are_granted_barred_or_repaired_by_their_recorded_state() {
    use df_account_app::wire::TrialView;
    use df_portal::app_api::ports::FinancePort;
    with_fixture(async |fixture, fake| {
        fixture.checkout(fake).await;
        let key = df_customer::EmailGrantKey::new([33; 32]);
        let connection = fixture.connection().await;
        // (id, address, address the key was made for, barred): what the account store records
        // at verification. 62 is barred and has moved on; 63 changed address after its key.
        for (id, address, keyed, barred) in [
            (61_u8, "orig@example.test", "orig@example.test", false),
            (62, "orig2@example.test", "orig2@example.test", true),
            (63, "stale@example.test", "before@example.test", false),
            (64, "fresh@example.test", "fresh@example.test", false),
            (66, "dup@example.test", "orig@example.test", false),
        ] {
            connection
                .client
                .execute(
                    "INSERT INTO accounts.account(account_id,email_normalized,email_display, \
                     email_verified_at_ms,status,credential_generation,created_at_ms, \
                     verified_email_key,trial_barred) \
                     VALUES($1,$2,$2,1,'active',1,1,$3,$4)",
                    &[&&[id; 16][..], &address, &&key.digest(keyed)[..], &barred],
                )
                .await
                .unwrap();
        }
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(key));
        let finance = Finance::new(fixture.connection().await, accounts).unwrap();
        let id = |byte: u8| AccountId::from_bytes(&[byte; 16]).unwrap();
        assert!(matches!(
            finance.overview(id(61), true).await.unwrap().trial,
            TrialView::Active { .. }
        ));
        let granted: Vec<u8> = connection
            .client
            .query_one(
                "SELECT trial_granted_key FROM accounts.account WHERE account_id = $1",
                &[&&[61_u8; 16][..]],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            granted,
            df_customer::EmailGrantKey::new([33; 32])
                .digest("orig@example.test")
                .to_vec(),
            "the ledger grant and the account's record are one commit"
        );
        assert_eq!(
            finance.overview(id(62), true).await.unwrap().trial,
            TrialView::NotEligible,
            "barred: the address already received a trial"
        );
        assert_eq!(
            finance.overview(id(63), true).await.unwrap().trial,
            TrialView::Active {
                granted_micro_dollars: 10_000_000,
                remaining_micro_dollars: 10_000_000
            },
            "a key that described an older address is made current, then the grant goes through"
        );
        assert!(matches!(
            finance.overview(id(64), true).await.unwrap().trial,
            TrialView::Active { .. }
        ));
        // 66's stored key described another address; it is made current, and the new address
        // (never granted) gets its trial.
        assert!(matches!(
            finance.overview(id(66), true).await.unwrap().trial,
            TrialView::Active { .. }
        ));
        let grants: i64 = connection
            .client
            .query_one("SELECT count(*) FROM finance.trial_grant", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            grants, 4,
            "the barred account got nothing; the repaired ones and the fresh one got one each"
        );
        // The durable step after verification: account 65 was marked due when it verified.
        connection
            .client
            .execute(
                concat!(
                    "INSERT INTO accounts.account(account_id,email_normalized,email_display,",
                    "email_verified_at_ms,status,credential_generation,created_at_ms,",
                    "verified_email_key,trial_due) VALUES($1,$2,$2,1,'active',1,1,$3,true)"
                ),
                &[
                    &&[65_u8; 16][..],
                    &"worker@example.test",
                    &&df_customer::EmailGrantKey::new([33; 32]).digest("worker@example.test")[..],
                ],
            )
            .await
            .unwrap();
        // The fixture's own account (51) has no recorded key, so the worker lists it as well.
        assert_eq!(finance.grant_due_trials().await.unwrap(), 2);
        assert!(matches!(
            finance.overview(id(65), true).await.unwrap().trial,
            TrialView::Active { .. }
        ));
        let due: i64 = connection
            .client
            .query_one("SELECT count(*) FROM accounts.account WHERE trial_due", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(due, 0, "the worker cleared the mark");
    })
    .await;
}

/// Fails when `needle` is in any text, JSON or bytea column of the tables of `schemas`.
async fn assert_address_nowhere(client: &tokio_postgres::Client, schemas: &[&str], needle: &str) {
    let columns = client
        .query(
            "SELECT table_schema, table_name, column_name, data_type \
             FROM information_schema.columns c \
             WHERE table_schema = ANY($1) AND data_type IN ('text', 'character varying', \
             'jsonb', 'json', 'bytea') AND EXISTS (SELECT 1 FROM information_schema.tables t \
             WHERE t.table_schema = c.table_schema AND t.table_name = c.table_name \
             AND t.table_type = 'BASE TABLE')",
            &[&schemas],
        )
        .await
        .unwrap();
    assert!(!columns.is_empty());
    for column in columns {
        let (schema, table, name, kind): (String, String, String, String) =
            (column.get(0), column.get(1), column.get(2), column.get(3));
        // A bytea column is searched for the bytes of the needle, not its rendered text.
        let test = if kind == "bytea" {
            format!("position(convert_to($1, 'UTF8') in \"{name}\") > 0")
        } else {
            format!("\"{name}\"::text ILIKE '%' || $1 || '%'")
        };
        let found: i64 = client
            .query_one(
                &format!("SELECT count(*) FROM \"{schema}\".\"{table}\" WHERE {test}"),
                &[&needle],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(found, 0, "{needle} left in {schema}.{table}.{name}");
    }
}

#[tokio::test]
async fn the_trial_follows_the_real_account_lifecycle_through_the_ledger() {
    use df_account_app::wire::TrialView;
    use df_customer::{
        EmailChangeDecision, MailPurpose, Reauthentication,
        contract::{Harness, PASSWORD, client},
    };
    use df_portal::app_api::ports::FinancePort;
    with_fixture(async |fixture, fake| {
        fixture.checkout(fake).await;
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            4,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [33; 32],
        )));
        let harness = Harness::start(accounts.clone()).await;
        let finance = Finance::new(fixture.connection().await, accounts.clone()).unwrap();
        let db = fixture.connection().await;
        let day = 24 * 60 * 60_000;
        let key = |address: &str| df_customer::EmailGrantKey::new([33; 32]).digest(address);
        let ledger = async || -> (i64, i64) {
            let row = db
                .client
                .query_one(
                    "SELECT count(*), coalesce(sum(l.original_micro_dollars),0)::bigint \
                     FROM finance.trial_grant t JOIN finance.funding_lot l USING(lot_id)",
                    &[],
                )
                .await
                .unwrap();
            (row.get(0), row.get(1))
        };
        let change_address = async |caller: &df_customer::Authenticated, old: &str, new: &str| {
            let sent = harness.mail.messages().len();
            harness
                .service
                .request_email_change(caller, PASSWORD, new, harness.operation())
                .await
                .unwrap();
            harness.mail.wait_for(sent + 2).await;
            let tokens = [
                harness
                    .mail
                    .last_token(new, MailPurpose::EmailChangeNew)
                    .unwrap(),
                harness
                    .mail
                    .last_token(old, MailPurpose::EmailChangeOld)
                    .unwrap(),
            ];
            for token in &tokens {
                harness
                    .service
                    .confirm_email_change(token, EmailChangeDecision::Confirm, client(7))
                    .await
                    .unwrap();
            }
        };
        let close_and_purge = async |caller: &df_customer::Authenticated| {
            harness
                .service
                .close(caller, Reauthentication::Password(PASSWORD))
                .await
                .unwrap();
            harness.clock.advance_ms(30 * day);
            harness.service.run_retention_pass().await;
        };

        // The fixture's own verified account (51) has no recorded key: the worker derives it.
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        let trials = |count: i64| (count + 1, (count + 1) * 10_000_000);

        // Signup and verification queue the trial; the worker grants $10 once.
        let (robin, _) = harness.verified_account("robin@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        assert_eq!(ledger().await, trials(1));
        assert!(matches!(
            finance
                .overview(robin.account.id, true)
                .await
                .unwrap()
                .trial,
            TrialView::Active {
                granted_micro_dollars: 10_000_000,
                ..
            }
        ));

        // Deletion, then a fresh signup at the same address: no second trial. Nothing of the
        // address itself is left in the account or ledger tables.
        close_and_purge(&robin).await;
        assert_address_nowhere(&db.client, &["accounts", "finance"], "robin").await;
        let ledger_role_reaches_claim: bool = db
            .client
            .query_one(
                "SELECT has_function_privilege('df_finance', \
                 'accounts.claim_trial(bytea, bytea)', 'EXECUTE')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert!(
            !ledger_role_reaches_claim,
            "the ledger role claims a trial only through the posting trigger"
        );
        let kept: i64 = db
            .client
            .query_one(
                "SELECT count(*) FROM accounts.email_tombstone WHERE email_digest = $1",
                &[&&key("robin@example.test")[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(kept, 1, "the address that received the trial is remembered");
        let (again, _) = harness.verified_account("robin@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 0);
        assert_eq!(
            finance
                .overview(again.account.id, true)
                .await
                .unwrap()
                .trial,
            TrialView::NotEligible
        );
        assert_eq!(ledger().await, trials(1));

        // A confirmed change of address before the grant: the grant is for the new address, once.
        let (sam, _) = harness.verified_account("sam@example.test").await;
        change_address(&sam, "sam@example.test", "sam2@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        assert_eq!(ledger().await, trials(2));
        let granted: Vec<u8> = db
            .client
            .query_one(
                "SELECT trial_granted_key FROM accounts.account WHERE account_id = $1",
                &[&&sam.account.id.as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(granted, key("sam2@example.test").to_vec());
        // A later change starts no second request. (The session still names the address it was
        // opened with, which is where the old-address mail goes.)
        change_address(&sam, "sam@example.test", "sam3@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 0);
        assert_eq!(ledger().await, trials(2));

        // An address that received a trial on a deleted account stays refused when another
        // account confirms a move to it before its own grant.
        let (cara, _) = harness.verified_account("cara@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        close_and_purge(&cara).await;
        let (dee, _) = harness.verified_account("dee@example.test").await;
        change_address(&dee, "dee@example.test", "cara@example.test").await;
        assert_eq!(finance.grant_due_trials().await.unwrap(), 0);
        assert_eq!(
            finance.overview(dee.account.id, true).await.unwrap().trial,
            TrialView::NotEligible
        );
        assert_eq!(ledger().await, trials(3));

        // A previous release verified these without recording the key (erin) or confirmed an
        // address change without updating it (frank): both are repaired when the trial is tried.
        harness.clock.advance_ms(2 * 60 * 60_000);
        let (erin, _) = harness.verified_account("erin@example.test").await;
        let (frank, _) = harness.verified_account("frank@example.test").await;
        // The worker handles these accounts too, so run it from a state the old release left.
        db.client
            .execute(
                "UPDATE accounts.account SET verified_email_key = NULL, trial_due = false \
                 WHERE account_id = $1",
                &[&&erin.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        db.client
            .execute(
                "UPDATE accounts.account SET verified_email_key = $2, trial_due = false \
                 WHERE account_id = $1",
                &[
                    &&frank.account.id.as_bytes()[..],
                    &&key("older@example.test")[..],
                ],
            )
            .await
            .unwrap();
        assert!(matches!(
            finance
                .overview(frank.account.id, true)
                .await
                .unwrap()
                .trial,
            TrialView::Active { .. }
        ));
        assert_eq!(
            finance.grant_due_trials().await.unwrap(),
            1,
            "erin is listed without a key"
        );
        assert_eq!(ledger().await, trials(5));

        // A previous release changes an address without touching the key (ivy): the database
        // refuses a claim made with the old address's key, the worker finds the account because
        // the two addresses differ, repairs it and grants for the address it has now.
        let (ivy, _) = harness.verified_account("ivy@example.test").await;
        db.client
            .execute(
                "UPDATE accounts.account SET email_normalized = 'ivy2@example.test', \
                 email_display = 'ivy2@example.test', trial_due = false WHERE account_id = $1",
                &[&&ivy.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        let claimed_for_old_address: bool = db
            .client
            .query_one(
                "SELECT accounts.claim_trial($1, $2)",
                &[
                    &&ivy.account.id.as_bytes()[..],
                    &&key("ivy@example.test")[..],
                ],
            )
            .await
            .unwrap()
            .get(0);
        assert!(!claimed_for_old_address);
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        assert_eq!(ledger().await, trials(6));
        let granted: Vec<u8> = db
            .client
            .query_one(
                "SELECT trial_granted_key FROM accounts.account WHERE account_id = $1",
                &[&&ivy.account.id.as_bytes()[..]],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(granted, key("ivy2@example.test").to_vec());

        // The ledger insert fails after the account's claim: both roll back, the balance still
        // reads, and the request survives for a later attempt.
        harness.clock.advance_ms(2 * 60 * 60_000);
        let (gina, _) = harness.verified_account("gina@example.test").await;
        db.client
            .batch_execute(
                "CREATE FUNCTION finance.zz_fail() RETURNS trigger LANGUAGE plpgsql AS \
                 $$ BEGIN RAISE EXCEPTION 'forced'; END $$; \
                 CREATE TRIGGER zz_fail BEFORE INSERT ON finance.trial_grant \
                 FOR EACH ROW EXECUTE FUNCTION finance.zz_fail()",
            )
            .await
            .unwrap();
        assert_eq!(
            finance.overview(gina.account.id, true).await.unwrap().trial,
            TrialView::Pending,
            "a failed grant never fails the overview"
        );
        let after_failure = db
            .client
            .query_one(
                "SELECT trial_granted_key IS NULL, trial_due FROM accounts.account \
                 WHERE account_id = $1",
                &[&&gina.account.id.as_bytes()[..]],
            )
            .await
            .unwrap();
        assert!(
            after_failure.get::<_, bool>(0),
            "the account's claim rolled back"
        );
        assert!(after_failure.get::<_, bool>(1), "the request is kept");
        assert_eq!(ledger().await, trials(6));
        // The failure was written to the account (one attempt, a pause in the future) ...
        let standing = accounts.trial_standing(gina.account.id).await.unwrap();
        assert_eq!(standing.failures, 1, "the failed attempt was recorded");
        let now = df_customer::Clock::now_ms(&df_customer::SystemClock);
        assert!(standing.retry_after_ms.is_some_and(|after| after > now));
        // ... and the failing trigger is still installed, so a second attempt would add a second
        // failure: the pause is what keeps the worker from making it.
        assert_eq!(finance.grant_due_trials().await.unwrap(), 0);
        assert_eq!(
            accounts
                .trial_standing(gina.account.id)
                .await
                .unwrap()
                .failures,
            1,
            "no attempt was made during the pause"
        );
        db.client
            .batch_execute("DROP TRIGGER zz_fail ON finance.trial_grant")
            .await
            .unwrap();
        db.client
            .execute(
                "UPDATE accounts.account SET trial_retry_after_ms = NULL",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        assert_eq!(ledger().await, trials(7));

        // An attempt that meets a closing account is refused by the claim and leaves the request
        // alone; the account reopens, and the request is still there to be granted.
        harness.clock.advance_ms(2 * 60 * 60_000);
        let (hana, _) = harness.verified_account("hana@example.test").await;
        harness
            .service
            .close(&hana, Reauthentication::Password(PASSWORD))
            .await
            .unwrap();
        finance.overview(hana.account.id, true).await.unwrap();
        let due = async || -> bool {
            db.client
                .query_one(
                    "SELECT trial_due FROM accounts.account WHERE account_id = $1",
                    &[&&hana.account.id.as_bytes()[..]],
                )
                .await
                .unwrap()
                .get(0)
        };
        assert!(due().await, "the refusal did not clear the request");
        harness.log_in("hana@example.test", PASSWORD).await;
        db.client
            .execute(
                "UPDATE accounts.account SET trial_retry_after_ms = NULL",
                &[],
            )
            .await
            .unwrap();
        assert!(due().await);
        assert_eq!(finance.grant_due_trials().await.unwrap(), 1);
        assert_eq!(ledger().await, trials(8));
    })
    .await;
}

#[tokio::test]
async fn a_lost_finance_connection_is_replaced_and_the_balance_and_the_pending_grant_recover() {
    use df_account_app::wire::TrialView;
    use df_customer::contract::Harness;
    use df_portal::app_api::ports::FinancePort;
    with_fixture(async |fixture, fake| {
        fixture.checkout(fake).await;
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [33; 32],
        )));
        let harness = Harness::start(accounts.clone()).await;
        let config = fixture.config.clone();
        let finance = Finance::new(fixture.connection().await, accounts.clone())
            .unwrap()
            .with_reconnect(std::sync::Arc::new(move || {
                let config = config.clone();
                Box::pin(async move {
                    Connection::open(&config, &PostgresTransport::PlaintextLoopbackOnly).await
                })
            }));
        let db = fixture.connection().await;
        assert_eq!(
            finance.grant_due_trials().await.unwrap(),
            1,
            "the fixture's own account"
        );
        let (erin, _) = harness.verified_account("erin@example.test").await;
        // The connection dies under the adapter, as when the database restarts.
        db.client
            .execute(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE datname = current_database() AND pid <> pg_backend_pid() \
                 AND application_name <> ''",
                &[],
            )
            .await
            .unwrap();
        // Wait until the adapter's connection reports closed (the termination is asynchronous).
        for _ in 0..50 {
            if finance.overview(erin.account.id, false).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // The next reads reconnect without a restart, and the pending grant is made.
        let overview = tokio::time::timeout(
            Duration::from_secs(15),
            finance.overview(erin.account.id, true),
        )
        .await
        .expect("a bounded reconnect")
        .expect("the balance reads again");
        assert!(matches!(
            overview.trial,
            TrialView::Active {
                granted_micro_dollars: 10_000_000,
                ..
            }
        ));
    })
    .await;
}

#[tokio::test]
async fn readers_of_a_lost_finance_connection_open_one_replacement_between_them() {
    use df_customer::contract::Harness;
    use df_portal::app_api::ports::FinancePort;
    with_fixture(async |fixture, fake| {
        fixture.checkout(fake).await;
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [33; 32],
        )));
        let harness = Harness::start(accounts.clone()).await;
        let (erin, _) = harness.verified_account("erin@example.test").await;
        let openings = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = openings.clone();
        let config = fixture.config.clone();
        let finance = Finance::new(fixture.connection().await, accounts.clone())
            .unwrap()
            .with_reconnect(std::sync::Arc::new(move || {
                let config = config.clone();
                let counted = counted.clone();
                Box::pin(async move {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    // A slow opening, so every reader meets it in progress.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    Connection::open(&config, &PostgresTransport::PlaintextLoopbackOnly).await
                })
            }));
        let db = fixture.connection().await;
        db.client
            .execute(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE datname = current_database() AND pid <> pg_backend_pid() \
                 AND application_name <> ''",
                &[],
            )
            .await
            .unwrap();
        // Wait until the terminations have taken effect everywhere.
        for _ in 0..100 {
            let left: i64 = db
                .client
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() \
                     AND pid <> pg_backend_pid() AND application_name <> ''",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            if left == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let readers: Vec<_> = (0..8)
            .map(|_| {
                let finance = finance.clone();
                let account = erin.account.id;
                tokio::spawn(async move { finance.overview(account, false).await.is_ok() })
            })
            .collect();
        let mut recovered = 0;
        for reader in readers {
            recovered += usize::from(reader.await.unwrap());
        }
        assert_eq!(
            openings.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one opening served all eight readers"
        );
        assert_eq!(recovered, 8, "every reader waited for it and then read");
    })
    .await;
}

#[tokio::test]
async fn a_payment_posted_under_the_pre_mode_key_is_not_credited_again_after_an_upgrade() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[16; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        // The previous build posted this test payment under the plain `stripe` key and stopped
        // before marking the receipt paid.
        checkout
            .finance
            .stripe_purchase(
                account(),
                2000,
                &created.checkout_id,
                false,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        let app = router(checkout.clone());
        assert_eq!(
            deliver(&app, &event(&created.checkout_id, "evt_upgrade"), SECRET).await,
            StatusCode::OK
        );
        let lots: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(*) FROM finance.funding_lot WHERE class = 'purchased'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(lots, 1);
        assert_eq!(fixture.balance().await, (0, 0));
    })
    .await;
}

#[tokio::test]
async fn replaying_an_issued_operation_at_the_limit_returns_the_stored_checkout_without_quota() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let limit = df_customer::Tunables::default()
            .policy(df_customer::ThrottleScope::CheckoutPerAccount)
            .limit;
        let first = OperationId::from_bytes(&[100; 16]).unwrap();
        let created = checkout.create(account(), 2000, first, None).await.unwrap();
        for index in 1..limit {
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[100 + u8::try_from(index).unwrap(); 16]).unwrap(),
                    None,
                )
                .await
                .unwrap();
        }
        assert!(matches!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[99; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Throttled)
        ));
        // The refused request left no receipt behind, and replays never spend quota.
        for _ in 0..3 {
            assert_eq!(
                checkout.create(account(), 2000, first, None).await.unwrap(),
                created
            );
        }
        assert!(matches!(
            checkout.create(account(), 1000, first, None).await,
            Err(PortError::Forbidden)
        ));
        assert_eq!(fake.requests.rows.lock().await.len(), limit as usize);
    })
    .await;
}

#[test]
fn settlement_claims_never_take_or_release_creation_slots() {
    let state = std::sync::Mutex::new(stripe::CreationState::default());
    let account = [7; 16];
    let first = stripe::claim_creation(&state, account, [1; 16]).unwrap();
    let second = stripe::claim_creation(&state, account, [2; 16]).unwrap();
    assert!(stripe::claim_creation(&state, account, [3; 16]).is_err());
    // An approved order's capture still runs with every creation slot taken.
    let capture = stripe::claim_settlement(&state, account, [4; 16]).unwrap();
    assert!(stripe::claim_settlement(&state, account, [4; 16]).is_err());
    drop(capture);
    assert!(stripe::claim_creation(&state, account, [3; 16]).is_err());
    drop((first, second));
    assert!(stripe::claim_creation(&state, account, [3; 16]).is_ok());
}

#[tokio::test]
async fn production_ledger_refuses_test_postings_and_test_receipt_blocks_startup() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let mut connection = fixture.connection().await;
        // A recorded test-mode receipt with no ledger posting at all is enough to refuse startup.
        checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[18; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(
            crate::runtime::refuse_test_credit(&connection.client).await,
            Err(crate::runtime::OpenError::TestCreditInProductionLedger)
        ));
        // Once the ledger is marked production, no process posts test money to it, whatever its
        // own profile; a live-keyed posting still goes through.
        assert!(matches!(
            crate::runtime::mark_ledger_production(&mut connection.client).await,
            Err(crate::runtime::OpenError::TestCreditInProductionLedger)
        ));
        connection
            .client
            .execute("DELETE FROM hosted.stripe_checkout", &[])
            .await
            .unwrap();
        crate::runtime::mark_ledger_production(&mut connection.client)
            .await
            .unwrap();
        assert!(matches!(
            checkout
                .finance
                .stripe_purchase(
                    account(),
                    2000,
                    &"00".repeat(16),
                    true,
                    &crate::finance::Facts::default()
                )
                .await,
            Err(PortError::Forbidden)
        ));
        live_receipt(fixture, 1).await;
        assert!(
            checkout
                .finance
                .stripe_purchase(
                    account(),
                    2000,
                    &"01".repeat(16),
                    false,
                    &crate::finance::Facts::default()
                )
                .await
                .is_ok()
        );
    })
    .await;
}

#[tokio::test]
async fn a_production_profile_refuses_a_ledger_holding_test_mode_credit() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let connection = fixture.connection().await;
        crate::runtime::refuse_test_credit(&connection.client)
            .await
            .unwrap();
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[17; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        checkout
            .finance
            .stripe_purchase(
                account(),
                2000,
                &created.checkout_id,
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        assert!(matches!(
            crate::runtime::refuse_test_credit(&connection.client).await,
            Err(crate::runtime::OpenError::TestCreditInProductionLedger)
        ));
    })
    .await;
}

fn charge_event(kind: &str, id: &str, object: Value) -> Value {
    json!({"id": id, "type": kind, "data": {"object": object}})
}

/// A paid session event that also carries the payment intent a later refund or dispute names.
fn paid_with_intent(operation: &str, id: &str, intent: &str) -> Value {
    let mut paid = event(operation, id);
    paid["data"]["object"]["payment_intent"] = json!(intent);
    paid
}

/// `(charged back, state)` of the test lot, in micro-dollars.
async fn lot(fixture: &Fixture) -> (i64, String) {
    let row = fixture
        .connection()
        .await
        .client
        .query_one(
            "SELECT coalesce(sum(charged_back_micro_dollars + refunded_micro_dollars),0)::bigint,\
             min(state) \
             FROM finance.funding_lot WHERE processor='stripe_test'",
            &[],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

async fn status_of(checkout: &Checkout, created: &CheckoutCreated) -> CheckoutStatus {
    checkout
        .status(
            account(),
            CheckoutId::from_hex(&created.checkout_id).unwrap(),
        )
        .await
        .unwrap()
        .status
}

async fn settled(
    fixture: &Fixture,
    fake: &FakeStripe,
    operation: u8,
    intent: &str,
) -> (Checkout, CheckoutCreated, Router) {
    let checkout = fixture.checkout(fake).await;
    let created = checkout
        .create(
            account(),
            2000,
            OperationId::from_bytes(&[operation; 16]).unwrap(),
            None,
        )
        .await
        .unwrap();
    let app = router(checkout.clone());
    let paid = paid_with_intent(&created.checkout_id, &format!("evt_paid_{intent}"), intent);
    assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
    (checkout, created, app)
}

async fn send(app: &Router, kind: &str, id: &str, object: Value) -> StatusCode {
    deliver(app, &charge_event(kind, id, object), SECRET).await
}

#[tokio::test]
async fn a_dispute_holds_the_credit_then_a_win_releases_it_and_a_loss_writes_it_off() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 30, "pi_hold").await;
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
        let dispute = |id: &str, status: &str| {
            json!({"id": id, "payment_intent": "pi_hold", "amount": 2000, "status": status})
        };
        // Opening a dispute holds the credit: shown as on hold, frozen, nothing lost yet.
        let opened = dispute("dp_1", "needs_response");
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_d1", opened).await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::OnHold);
        assert_eq!(lot(fixture).await, (0, "frozen".to_owned()));
        // Winning releases it.
        let won = dispute("dp_1", "won");
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_d1c", won).await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
        assert_eq!(lot(fixture).await, (0, "active".to_owned()));
        // A second dispute that is lost writes the purchase off once, even if redelivered.
        for _ in 0..2 {
            let opened = dispute("dp_2", "needs_response");
            assert_eq!(
                send(&app, "charge.dispute.created", "evt_d2", opened).await,
                StatusCode::OK
            );
        }
        for _ in 0..2 {
            let lost = dispute("dp_2", "lost");
            assert_eq!(
                send(&app, "charge.dispute.closed", "evt_d2c", lost).await,
                StatusCode::OK
            );
        }
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
    })
    .await;
}

#[tokio::test]
async fn partial_refunds_write_off_exactly_the_cumulative_amount_and_never_more_than_the_charge() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 31, "pi_part").await;
        let refund = |cumulative: u64| {
            json!({"id": "ch_1", "payment_intent": "pi_part", "amount": 2000,
                   "amount_refunded": cumulative, "refunded": cumulative >= 2000})
        };
        // 5.00 refunded, delivered twice: 5.00 is written off once.
        for _ in 0..2 {
            assert_eq!(
                send(&app, "charge.refunded", "evt_r1", refund(500)).await,
                StatusCode::OK
            );
        }
        assert_eq!(lot(fixture).await.0, 5_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
        // The cumulative total rises to 15.00: exactly 10.00 more.
        assert_eq!(
            send(&app, "charge.refunded", "evt_r2", refund(1500)).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 15_000_000);
        // A dispute for the whole charge holds only what is left, and losing it books only that.
        let dispute = |status: &str| {
            json!({"id": "dp_p", "payment_intent": "pi_part", "amount": 2000, "status": status})
        };
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_dp", dispute("needs_response")).await,
            StatusCode::OK
        );
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_dpc", dispute("lost")).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
        // The full refund that follows finds nothing left to take.
        assert_eq!(
            send(&app, "charge.refunded", "evt_r3", refund(2000)).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
    })
    .await;
}

#[tokio::test]
async fn a_refund_during_a_dispute_waits_for_it_and_never_books_the_principal_twice() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 32, "pi_both").await;
        let dispute = |status: &str| {
            json!({"id": "dp_b", "payment_intent": "pi_both", "amount": 2000, "status": status})
        };
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_b1", dispute("needs_response")).await,
            StatusCode::OK
        );
        // The full refund arrives while the dispute is open: the lot is frozen, so there is no
        // available credit to take and the refund waits for the hold.
        let refund = json!({"id": "ch_b", "payment_intent": "pi_both", "amount": 2000,
                            "amount_refunded": 2000, "refunded": true});
        assert_eq!(
            send(&app, "charge.refunded", "evt_b2", refund).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await, (0, "frozen".to_owned()));
        // The dispute is lost and takes the whole lot; the waiting refund finds nothing left.
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_b3", dispute("lost")).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
        // A dispute opened after the money is gone changes nothing.
        let late = json!({"id": "dp_late", "payment_intent": "pi_both", "amount": 2000,
                          "status": "needs_response"});
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_b4", late).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
    })
    .await;
}

/// Links a payment intent to a checkout the way Stripe knows it (its session for that intent).
fn linked(fake: &FakeStripe, intent: &str, created: &CheckoutCreated) {
    fake.link(intent, &created.checkout_id);
}

async fn lots_posted(fixture: &Fixture) -> i64 {
    fixture.balance().await.0
}

#[tokio::test]
async fn a_refund_delivered_before_the_paid_event_never_makes_the_credit_spendable() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[33; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        linked(fake, "pi_early", &created);
        let app = router(checkout.clone());
        let refund = json!({"id": "ch_o", "payment_intent": "pi_early", "amount": 2000,
                            "amount_refunded": 2000, "refunded": true});
        // The refund arrives first: recorded against the receipt, nothing posted.
        assert_eq!(
            send(&app, "charge.refunded", "evt_o1", refund).await,
            StatusCode::OK
        );
        assert_eq!(lots_posted(fixture).await, 0);
        // The paid event lands: the posting and the refund commit together, so the lot is never
        // spendable; it exists only as a lot that was refunded in full.
        let paid = paid_with_intent(&created.checkout_id, "evt_o2", "pi_early");
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        assert_eq!(lot(fixture).await, (20_000_000, "active".to_owned()));
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
    })
    .await;
}

#[tokio::test]
async fn a_partial_refund_before_the_paid_event_is_applied_in_the_posting_step() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[34; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        linked(fake, "pi_part_early", &created);
        let app = router(checkout.clone());
        let refund = json!({"id": "ch_p", "payment_intent": "pi_part_early", "amount": 2000,
                            "amount_refunded": 500, "refunded": false});
        assert_eq!(
            send(&app, "charge.refunded", "evt_pe1", refund).await,
            StatusCode::OK
        );
        let paid = paid_with_intent(&created.checkout_id, "evt_pe2", "pi_part_early");
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        // The 5.00 refund was taken in the same locked step that posted the purchase.
        assert_eq!(lot(fixture).await.0, 5_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn a_dispute_close_delivered_before_its_open_is_applied_and_the_late_open_changes_nothing() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 36, "pi_close_first").await;
        let dispute = |status: &str| {
            json!({
                "id": "dp_cf",
                "payment_intent": "pi_close_first",
                "amount": 2000,
                "status": status
            })
        };
        // A loss delivered first writes the purchase off and holds nothing back.
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_cf1", dispute("lost")).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
        // The open that arrives late finds the dispute settled and changes nothing, even twice.
        for _ in 0..2 {
            assert_eq!(
                send(
                    &app,
                    "charge.dispute.created",
                    "evt_cf2",
                    dispute("needs_response")
                )
                .await,
                StatusCode::OK
            );
        }
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);

        // A win delivered first leaves the credit spendable and a late open never holds it.
        let (checkout, created, app) = settled(fixture, fake, 37, "pi_win_first").await;
        let won = |status: &str| {
            json!({
                "id": "dp_wf",
                "payment_intent": "pi_win_first",
                "amount": 2000,
                "status": status
            })
        };
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_wf1", won("won")).await,
            StatusCode::OK
        );
        assert_eq!(
            send(
                &app,
                "charge.dispute.created",
                "evt_wf2",
                won("needs_response")
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn a_replayed_open_after_a_win_and_a_warning_closure_never_hold_the_credit() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 38, "pi_replay").await;
        let dispute = |id: &str, status: &str| {
            json!({"id": id, "payment_intent": "pi_replay", "amount": 2000, "status": status})
        };
        for (id, closed) in [("dp_r1", "won"), ("dp_r2", "warning_closed")] {
            assert_eq!(
                send(
                    &app,
                    "charge.dispute.created",
                    &format!("evt_{id}o"),
                    dispute(id, "needs_response"),
                )
                .await,
                StatusCode::OK
            );
            assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::OnHold);
            assert_eq!(
                send(
                    &app,
                    "charge.dispute.closed",
                    &format!("evt_{id}c"),
                    dispute(id, closed),
                )
                .await,
                StatusCode::OK
            );
            assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
            // The open delivered again after the close does not hold the credit again.
            assert_eq!(
                send(
                    &app,
                    "charge.dispute.created",
                    &format!("evt_{id}o"),
                    dispute(id, "needs_response"),
                )
                .await,
                StatusCode::OK
            );
            assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
            assert_eq!(lot(fixture).await, (0, "active".to_owned()));
        }
    })
    .await;
}

#[tokio::test]
async fn a_partly_lost_dispute_leaves_the_rest_of_the_purchase_spendable() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 39, "pi_partial").await;
        let dispute = |status: &str| {
            json!({"id": "dp_pl", "payment_intent": "pi_partial", "amount": 500, "status": status})
        };
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_pl1", dispute("needs_response")).await,
            StatusCode::OK
        );
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_pl2", dispute("lost")).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 5_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn a_purchase_credited_before_receipts_carried_the_intent_is_linked_by_stripe_and_reversed() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[40; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let app = router(checkout.clone());
        // An older build credited this payment without recording its intent.
        assert_eq!(
            deliver(&app, &event(&created.checkout_id, "evt_old"), SECRET).await,
            StatusCode::OK
        );
        let refund = json!({"id": "ch_old", "payment_intent": "pi_old", "amount": 2000,
                            "amount_refunded": 2000, "refunded": true});
        // Stripe does not know the intent: another business's charge, acknowledged and kept
        // nowhere.
        assert_eq!(
            send(&app, "charge.refunded", "evt_old1", refund.clone()).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 0);
        let facts: i64 = fixture
            .connection()
            .await
            .client
            .query_one("SELECT count(*) FROM hosted.checkout_refund", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(facts, 0);
        // Stripe names the checkout behind the intent: the refund finds its receipt and applies.
        linked(fake, "pi_old", &created);
        assert_eq!(
            send(&app, "charge.refunded", "evt_old2", refund).await,
            StatusCode::OK
        );
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
        // A lookup that fails is retried by Stripe, not acknowledged.
        *fake.requests.lookup_status.lock().unwrap() = Some(StatusCode::SERVICE_UNAVAILABLE);
        let unknown = json!({"id": "ch_x", "payment_intent": "pi_unlinked", "amount": 2000,
                             "amount_refunded": 2000, "refunded": true});
        assert_eq!(
            send(&app, "charge.refunded", "evt_old3", unknown).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
    })
    .await;
}

#[tokio::test]
async fn refunds_and_dispute_events_racing_across_instances_settle_to_one_total() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 41, "pi_race").await;
        // A second instance on its own connections shares the database, not the process.
        let other = router(fixture.checkout(fake).await);
        let refund = json!({"id": "ch_race", "payment_intent": "pi_race", "amount": 2000,
                            "amount_refunded": 2000, "refunded": true});
        let open = json!({"id": "dp_race", "payment_intent": "pi_race", "amount": 2000,
                          "status": "needs_response"});
        let lost = json!({"id": "dp_race", "payment_intent": "pi_race", "amount": 2000,
                          "status": "lost"});
        let (first, second, third) = tokio::join!(
            send(&app, "charge.refunded", "evt_rc1", refund),
            send(&other, "charge.dispute.created", "evt_rc2", open),
            send(&other, "charge.dispute.closed", "evt_rc3", lost),
        );
        assert_eq!(
            (first, second, third),
            (StatusCode::OK, StatusCode::OK, StatusCode::OK)
        );
        // Whatever the order, the 20.00 is taken exactly once and the receipt agrees with the
        // ledger.
        assert_eq!(lot(fixture).await.0, 20_000_000);
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Failed);
    })
    .await;
}

#[tokio::test]
async fn an_issued_checkout_replays_and_reports_from_the_receipts_alone() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let request = OperationId::from_bytes(&[42; 16]).unwrap();
        let created = checkout
            .create(account(), 2000, request, None)
            .await
            .unwrap();
        // Whatever processor a deployment runs, the neutral reads over the receipts answer.
        let connection = fixture.connection().await;
        let stored = processor::stored_checkout(&connection, account(), request, 2000)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.0, created);
        assert_eq!(
            processor::stored_checkout(&connection, account(), request, 1000).await,
            Err(PortError::Forbidden)
        );
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            processor::stored_status(&connection, account(), id)
                .await
                .unwrap()
                .status,
            CheckoutStatus::Pending
        );
    })
    .await;
}

#[tokio::test]
async fn two_instances_that_both_reach_stripe_return_the_one_stored_checkout() {
    with_controlled_fixture(async |fixture, fake| {
        let first = fixture.checkout(fake).await;
        let second = fixture.checkout(fake).await;
        let request = OperationId::from_bytes(&[43; 16]).unwrap();
        fake.control().is_blocked.store(true, Ordering::SeqCst);
        let waiting = {
            let first = first.clone();
            tokio::spawn(async move { first.create(account(), 2000, request, None).await })
        };
        fake.control().entered.acquire().await.unwrap().forget();
        // The second instance reaches Stripe too (its claims are its own) and stores the session.
        fake.control().is_blocked.store(false, Ordering::SeqCst);
        let stored = second.create(account(), 2000, request, None).await.unwrap();
        // The first instance then gets the same session back and finds the receipt already
        // holds it.
        fake.control().release.add_permits(1);
        assert_eq!(waiting.await.unwrap().unwrap(), stored);
        assert_eq!(fake.requests.rows.lock().await.len(), 2);
    })
    .await;
}

#[tokio::test]
async fn a_production_ledger_refuses_test_receipts_and_postings_in_the_database_itself() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let mut connection = fixture.connection().await;
        crate::runtime::mark_ledger_production(&mut connection.client)
            .await
            .unwrap();
        // The mark survives a restart (it is a row) and the checkout creating a test receipt is
        // refused by the receipt table itself, so no test receipt can block the next start.
        assert!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[44; 16]).unwrap(),
                    None
                )
                .await
                .is_err()
        );
        let receipts: i64 = connection
            .client
            .query_one("SELECT count(*) FROM hosted.stripe_checkout", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(receipts, 0);
        crate::runtime::mark_ledger_production(&mut connection.client)
            .await
            .unwrap();
        // The ledger table carries the same refusal beside the ledger's own write guard, so a
        // posting under a test key cannot commit whichever process, binary or path issues it.
        let armed: i64 = connection
            .client
            .query_one(
                "SELECT count(*) FROM pg_trigger \
                 WHERE tgname = 'refuse_test_money' AND tgenabled = 'O'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(armed, 3);
        assert!(matches!(
            checkout
                .finance
                .stripe_purchase(
                    account(),
                    2000,
                    &"02".repeat(16),
                    true,
                    &crate::finance::Facts::default(),
                )
                .await,
            Err(PortError::Forbidden)
        ));
    })
    .await;
}

// The fact set decides: order-free settlement, posted and restricted atomically.

fn permutations(items: &[usize]) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut all = Vec::new();
    for (index, first) in items.iter().enumerate() {
        let mut rest = items.to_vec();
        rest.remove(index);
        for mut tail in permutations(&rest) {
            tail.insert(0, *first);
            all.push(tail);
        }
    }
    all
}

/// The facts after `steps` of one arrival order. Each step sets one fact; a dispute that already
/// holds a final stage keeps it, as the receipt's record does.
fn facts_after(order: &[usize], steps: usize) -> crate::finance::Facts {
    use crate::finance::{DisputeFact, DisputeStage, RefundFact};
    let mut refunds = Vec::new();
    let mut disputes: Vec<DisputeFact> = Vec::new();
    let mut set = |id: &str, micro: u64, stage: DisputeStage| match disputes
        .iter_mut()
        .find(|dispute| dispute.id == id)
    {
        Some(known) if known.stage == DisputeStage::Open => known.stage = stage,
        Some(_) => {}
        None => disputes.push(DisputeFact {
            id: id.to_owned(),
            micro_dollars: micro,
            stage,
        }),
    };
    for step in order.iter().take(steps) {
        match step {
            0 => refunds.push(RefundFact {
                id: "re_1".to_owned(),
                micro_dollars: 5_000_000,
            }),
            1 => set("dp_a", 5_000_000, DisputeStage::Lost),
            2 => set("dp_b", 20_000_000, DisputeStage::Open),
            _ => set("dp_b", 20_000_000, DisputeStage::Released),
        }
    }
    crate::finance::Facts { disputes, refunds }
}

/// `(taken back, state)` of the lot a payment reference posted.
async fn lot_of_payment(fixture: &Fixture, reference: &str) -> (i64, String) {
    let row = fixture
        .connection()
        .await
        .client
        .query_one(
            "SELECT (charged_back_micro_dollars + refunded_micro_dollars)::bigint, state \
             FROM finance.funding_lot WHERE payment_ref=$1",
            &[&reference],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

#[tokio::test]
async fn every_arrival_order_of_the_same_facts_leaves_the_same_lot() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let keys = ["stripe_test", "stripe"];
        let mut outcomes = std::collections::BTreeSet::new();
        for (number, order) in permutations(&[0, 1, 2, 3]).iter().enumerate() {
            let reference = format!("{:032x}", number + 1);
            checkout
                .finance
                .stripe_purchase(
                    account(),
                    2000,
                    &reference,
                    true,
                    &crate::finance::Facts::default(),
                )
                .await
                .unwrap();
            for steps in 1..=order.len() {
                let facts = facts_after(order, steps);
                let ledger = checkout
                    .finance
                    .settle_purchase(&keys, &reference, &facts)
                    .await
                    .unwrap();
                let (taken, state) = lot_of_payment(fixture, &reference).await;
                // The lot is frozen exactly while a dispute is open, and what remains is what the
                // facts so far leave.
                let open = facts
                    .disputes
                    .iter()
                    .any(|dispute| dispute.stage == crate::finance::DisputeStage::Open);
                assert_eq!(
                    ledger.remaining_micro_dollars,
                    20_000_000 - u64::try_from(taken).unwrap()
                );
                assert_eq!(state == "frozen", open, "{order:?} after {steps}");
            }
            outcomes.insert(lot_of_payment(fixture, &reference).await);
        }
        // $5 refunded and $5 lost, whichever came first; the other dispute was released.
        assert_eq!(
            outcomes.into_iter().collect::<Vec<_>>(),
            vec![(10_000_000, "active".to_owned())]
        );
    })
    .await;
}

#[tokio::test]
async fn one_disputes_close_never_releases_another_disputes_hold() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let keys = ["stripe_test", "stripe"];
        let reference = "ab".repeat(16);
        let dispute = |id: &str| crate::finance::DisputeFact {
            id: id.to_owned(),
            micro_dollars: 20_000_000,
            stage: crate::finance::DisputeStage::Open,
        };
        let mut facts = crate::finance::Facts {
            disputes: vec![dispute("dp_1"), dispute("dp_2")],
            refunds: Vec::new(),
        };
        checkout
            .finance
            .stripe_purchase(account(), 2000, &reference, true, &facts)
            .await
            .unwrap();
        assert_eq!(lot_of_payment(fixture, &reference).await.1, "frozen");
        // The first closes in the seller's favour; the second is still open, so the lot stays held.
        facts.disputes[0].stage = crate::finance::DisputeStage::Released;
        checkout
            .finance
            .settle_purchase(&keys, &reference, &facts)
            .await
            .unwrap();
        assert_eq!(lot_of_payment(fixture, &reference).await.1, "frozen");
        facts.disputes[1].stage = crate::finance::DisputeStage::Released;
        checkout
            .finance
            .settle_purchase(&keys, &reference, &facts)
            .await
            .unwrap();
        assert_eq!(lot_of_payment(fixture, &reference).await.1, "active");
    })
    .await;
}

#[tokio::test]
async fn a_purchase_with_known_restrictions_commits_with_them_in_one_transaction() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let reference = "cd".repeat(16);
        let facts = crate::finance::Facts {
            disputes: vec![crate::finance::DisputeFact {
                id: "dp_x".to_owned(),
                micro_dollars: 20_000_000,
                stage: crate::finance::DisputeStage::Open,
            }],
            refunds: vec![crate::finance::RefundFact {
                id: "re_x".to_owned(),
                micro_dollars: 5_000_000,
            }],
        };
        let ledger = checkout
            .finance
            .stripe_purchase(account(), 2000, &reference, true, &facts)
            .await
            .unwrap();
        // The refund is taken from the available credit first, and the dispute then holds what is
        // left, in the same transaction.
        assert_eq!(ledger.remaining_micro_dollars, 15_000_000);
        assert_eq!(
            lot_of_payment(fixture, &reference).await,
            (5_000_000, "frozen".to_owned())
        );
        // The posting and the hold are events of one database transaction, so no reader ever saw
        // the lot unrestricted.
        let row = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(DISTINCT txid), count(*) FROM finance.event_marker \
                 WHERE event_kind IN ('purchase_applied','dispute_opened','dispute_closed')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(row.get::<_, i64>(0), 1);
        assert!(row.get::<_, i64>(1) >= 2);
    })
    .await;
}

// Upgrading a database that already holds holds, refunds and queued reversals.

#[tokio::test]
async fn an_upgrade_keeps_queued_reversals_and_turns_ledger_holds_into_facts() {
    with_fixture_unmigrated(async |fixture| {
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        // The database as the previous release left it: every migration but the settlement one.
        let before: Vec<(i32, &str)> = crate::database::MIGRATIONS
            .iter()
            .filter(|(number, _)| !matches!(*number, 107 | 109 | 111 | 112))
            .copied()
            .collect();
        let mut connection = fixture.connection().await;
        crate::database::apply(&mut connection, &before)
            .await
            .unwrap();
        connection
            .client
            .execute(
                "INSERT INTO accounts.account(\
                 account_id,email_normalized,email_display,email_verified_at_ms,status,\
                 credential_generation,created_at_ms\
                 ) VALUES($1,'stripelock@example.test','stripelock@example.test',1,'active',1,1) \
                 ON CONFLICT DO NOTHING",
                &[&&account().as_bytes()[..]],
            )
            .await
            .unwrap();
        let finance = Finance::new(fixture.connection().await, accounts).unwrap();
        let held = [0x11_u8; 16];
        let held_ref = df_commerce::finance_ids::hex(&held);
        finance
            .stripe_purchase(
                account(),
                2000,
                &held_ref,
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        // The earlier build opened the hold under the processor's own dispute id and flagged the
        // receipt.
        finance
            .open_dispute_for_test("stripe_test", &held_ref, "dp_old", 20_000_000)
            .await;
        for (operation, request, intent, paid) in [
            (held, [0xa1_u8; 16], "pi_old", true),
            ([0x22_u8; 16], [0xa2_u8; 16], "pi_wait", false),
        ] {
            connection
                .client
                .execute(
                    "INSERT INTO hosted.stripe_checkout(\
                 operation_id,account_id,request_id,amount_cents,currency,is_test_mode,\
                 stripe_session_id,redirect_url,paid,on_hold,payment_intent\
                 ) VALUES($1,$2,$3,2000,'usd',true,$4,'https://checkout.stripe.test/x',$5,$5,$6)",
                    &[
                        &&operation[..],
                        &&account().as_bytes()[..],
                        &&request[..],
                        &format!("cs_{intent}"),
                        &paid,
                        &intent,
                    ],
                )
                .await
                .unwrap();
        }
        // A refund Stripe delivered before its purchase was linked, still waiting.
        connection
            .client
            .execute(
                "INSERT INTO hosted.stripe_reversal(event_id,payment_intent,kind,object) \
             VALUES('evt_w','pi_wait','refunded',$1)",
                &[&json!({
                    "id": "ch_w",
                    "payment_intent": "pi_wait",
                    "amount": 2000,
                    "amount_refunded": 500
                })
                .to_string()],
            )
            .await
            .unwrap();
        crate::database::migrate(&mut connection).await.unwrap();
        // The waiting reversal is still there to be applied, not dropped.
        let waiting: i64 = connection
            .client
            .query_one(
                "SELECT count(*) FROM hosted.stripe_reversal WHERE NOT applied",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(waiting, 1);
        // The ledger's hold is now a fact of its receipt: open, for the disputed amount.
        let fact = connection
            .client
            .query_one(
                "SELECT amount_cents, state FROM hosted.checkout_dispute \
                 WHERE dispute_id='dp_old' AND operation_id=$1",
                &[&&held[..]],
            )
            .await
            .unwrap();
        assert_eq!(
            (fact.get::<_, i64>(0), fact.get::<_, String>(1)),
            (2000, "open".to_owned())
        );
        // Settling that fact set leaves the one existing hold alone, and the dispute's end
        // releases it.
        let keys = ["stripe_test", "stripe"];
        let mut facts = crate::finance::Facts {
            disputes: vec![crate::finance::DisputeFact {
                id: "dp_old".to_owned(),
                micro_dollars: 20_000_000,
                stage: crate::finance::DisputeStage::Open,
            }],
            refunds: Vec::new(),
        };
        finance
            .settle_purchase(&keys, &held_ref, &facts)
            .await
            .unwrap();
        assert_eq!(
            lot_of_payment(fixture, &held_ref).await,
            (0, "frozen".to_owned())
        );
        let disputes: i64 = connection
            .client
            .query_one("SELECT count(*) FROM finance.dispute", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(disputes, 1);
        facts.disputes[0].stage = crate::finance::DisputeStage::Released;
        finance
            .settle_purchase(&keys, &held_ref, &facts)
            .await
            .unwrap();
        assert_eq!(
            lot_of_payment(fixture, &held_ref).await,
            (0, "active".to_owned())
        );
    })
    .await;
}

#[tokio::test]
async fn a_reversal_that_waited_in_the_old_queue_is_applied_when_its_purchase_lands() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[61; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        linked(fake, "pi_queue", &created);
        fixture
            .connection()
            .await
            .client
            .execute(
                "INSERT INTO hosted.stripe_reversal(event_id,payment_intent,kind,object) \
             VALUES('evt_q','pi_queue','refunded',$1)",
                &[&json!({
                    "id": "ch_q",
                    "payment_intent": "pi_queue",
                    "amount": 2000,
                    "amount_refunded": 500
                })
                .to_string()],
            )
            .await
            .unwrap();
        let app = router(checkout.clone());
        let paid = paid_with_intent(&created.checkout_id, "evt_qp", "pi_queue");
        assert_eq!(deliver(&app, &paid, SECRET).await, StatusCode::OK);
        // The queued refund was applied with the posting: $5 gone, the rest spendable.
        assert_eq!(lot(fixture).await, (5_000_000, "active".to_owned()));
        let waiting: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(*) FROM hosted.stripe_reversal WHERE NOT applied",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(waiting, 0);
    })
    .await;
}

// The production fence holds against the runtime role.

/// The SQLSTATE a statement run as `role` fails with.
async fn refused_as(client: &tokio_postgres::Client, statement: &str) -> String {
    let error = client.batch_execute(statement).await.expect_err(statement);
    error
        .code()
        .map(|code| code.code().to_owned())
        .unwrap_or_else(|| "none".to_owned())
}

#[tokio::test]
async fn the_runtime_role_cannot_move_the_production_mark_or_post_test_money_after_it() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let role = format!("fence_{}", &fixture.name["stripelock_".len()..]);
        // The runtime role as the provisioning script grants it: every privilege on every hosted
        // table and function, and no ownership.
        fixture
            .connection()
            .await
            .client
            .batch_execute(&format!(
                "CREATE ROLE {role} LOGIN; \
                 GRANT USAGE ON SCHEMA hosted TO {role}; \
                 GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA hosted TO {role}; \
                 GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA hosted TO {role}"
            ))
            .await
            .unwrap();
        let mut config = fixture.config.clone();
        config.user(&role);
        let runtime = Connection::open(&config, &PostgresTransport::PlaintextLoopbackOnly)
            .await
            .unwrap();
        // It cannot write the mark, delete it, or switch off what enforces it.
        for statement in [
            "UPDATE hosted.ledger_environment SET is_production = true",
            "DELETE FROM hosted.ledger_environment",
            "INSERT INTO hosted.ledger_environment(only_row, is_production) VALUES (true, true) \
             ON CONFLICT (only_row) DO UPDATE SET is_production = true",
        ] {
            assert_eq!(
                refused_as(&runtime.client, statement).await,
                "DF002",
                "{statement}"
            );
        }
        assert_eq!(
            refused_as(
                &runtime.client,
                "ALTER TABLE hosted.stripe_checkout DISABLE TRIGGER refuse_test_money"
            )
            .await,
            "42501"
        );
        assert_eq!(
            refused_as(
                &runtime.client,
                "ALTER TABLE hosted.ledger_environment DISABLE TRIGGER guard_ledger_environment"
            )
            .await,
            "42501"
        );
        // It can mark the ledger through the one function, and cannot take the mark back.
        runtime
            .client
            .batch_execute("SELECT hosted.mark_ledger_production()")
            .await
            .unwrap();
        assert_eq!(
            refused_as(
                &runtime.client,
                "UPDATE hosted.ledger_environment SET is_production = false"
            )
            .await,
            "DF002"
        );
        // From then on the ledger itself refuses every kind of test money, whoever posts and
        // whatever the key is called, and takes live money.
        for processor in [
            "stripe_test",
            "paypal_sandbox",
            "development",
            "acme_test",
            "acme_sandbox",
        ] {
            assert_eq!(
                checkout
                    .finance
                    .post_unchecked_for_test(account(), processor, &"ef".repeat(16))
                    .await
                    .as_deref(),
                Some("DF001"),
                "{processor}"
            );
        }
        // A live payment whose live receipt is on record is taken.
        live_receipt(fixture, 0xef).await;
        assert_eq!(
            checkout
                .finance
                .post_unchecked_for_test(account(), "stripe", &"ef".repeat(16))
                .await,
            None
        );
        drop(runtime);
        fixture
            .connection()
            .await
            .client
            .batch_execute(&format!("DROP OWNED BY {role}; DROP ROLE {role}"))
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn marking_the_ledger_production_is_refused_while_it_holds_test_money() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        checkout
            .finance
            .stripe_purchase(
                account(),
                2000,
                &"ab".repeat(16),
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        let mut connection = fixture.connection().await;
        assert!(matches!(
            crate::runtime::mark_ledger_production(&mut connection.client).await,
            Err(crate::runtime::OpenError::TestCreditInProductionLedger)
        ));
        let marked: bool = connection
            .client
            .query_one("SELECT is_production FROM hosted.ledger_environment", &[])
            .await
            .unwrap()
            .get(0);
        assert!(!marked);
    })
    .await;
}

#[tokio::test]
async fn the_sweep_credits_a_paid_session_and_marks_an_expired_one_when_no_event_arrived() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let paid = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[81; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let lapsed = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[82; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        fake.set_session(&paid.checkout_id, "complete", "paid", "pi_swept");
        fake.set_session(&lapsed.checkout_id, "expired", "unpaid", "pi_none");
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.stripe_checkout \
                 SET created_at = clock_timestamp() - interval '10 minutes'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(checkout.sweep(10).await, 2);
        let id = CheckoutId::from_hex(&paid.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Paid
        );
        let id = CheckoutId::from_hex(&lapsed.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Expired
        );
        assert_eq!(fixture.balance().await, (1, 20_000_000));
        // The expired one is not asked after again, and the paid one is settled for good.
        assert_eq!(checkout.sweep(10).await, 0);
    })
    .await;
}

#[tokio::test]
async fn a_checkout_status_says_how_much_a_refund_took_back() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 90, "pi_taken").await;
        let refund = json!({"id": "ch_t", "payment_intent": "pi_taken", "amount": 2000,
                            "amount_refunded": 500, "refunded": false});
        assert_eq!(
            send(&app, "charge.refunded", "evt_tb", refund).await,
            StatusCode::OK
        );
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        let view = checkout.status(account(), id).await.unwrap();
        assert_eq!(view.status, CheckoutStatus::Paid);
        assert_eq!(view.taken_back_cents, 500);
    })
    .await;
}

#[tokio::test]
async fn a_refund_booked_before_the_upgrade_is_not_booked_again_when_stripe_replays_it() {
    with_fixture_unmigrated(async |fixture| {
        let accounts = PostgresAccountStore::open(
            fixture.config.clone(),
            PostgresTransport::PlaintextLoopbackOnly,
            2,
            TimeoutPolicy::NotChecked,
        )
        .await
        .unwrap()
        .with_email_grant_key(std::sync::Arc::new(df_customer::EmailGrantKey::new(
            [7; 32],
        )));
        let before: Vec<(i32, &str)> = crate::database::MIGRATIONS
            .iter()
            .filter(|(number, _)| !matches!(*number, 107 | 109 | 111 | 112))
            .copied()
            .collect();
        let mut connection = fixture.connection().await;
        crate::database::apply(&mut connection, &before)
            .await
            .unwrap();
        connection
            .client
            .execute(
                "INSERT INTO accounts.account(\
             account_id,email_normalized,email_display,email_verified_at_ms,status,\
             credential_generation,created_at_ms\
             ) VALUES($1,'stripelock@example.test','stripelock@example.test',1,'active',1,1) \
             ON CONFLICT DO NOTHING",
                &[&&account().as_bytes()[..]],
            )
            .await
            .unwrap();
        let finance = Finance::new(fixture.connection().await, accounts).unwrap();
        let operation = [0x33_u8; 16];
        let reference = df_commerce::finance_ids::hex(&operation);
        finance
            .stripe_purchase(
                account(),
                2000,
                &reference,
                true,
                &crate::finance::Facts::default(),
            )
            .await
            .unwrap();
        // The earlier build wrote a $5 refund off through a synthetic dispute under its own name.
        let legacy = format!("refund-{reference}:0");
        finance
            .open_dispute_for_test("stripe_test", &reference, &legacy, 5_000_000)
            .await;
        finance
            .lose_dispute_for_test("stripe_test", &reference, &legacy, 5_000_000)
            .await;
        connection
            .client
            .execute(
                "INSERT INTO hosted.stripe_checkout(\
             operation_id,account_id,request_id,amount_cents,currency,is_test_mode,\
             stripe_session_id,redirect_url,paid,payment_intent\
             ) VALUES($1,$2,$3,2000,'usd',true,'cs_leg','https://checkout.stripe.test/x',\
             true,'pi_leg')",
                &[
                    &&operation[..],
                    &&account().as_bytes()[..],
                    &&[0xa3_u8; 16][..],
                ],
            )
            .await
            .unwrap();
        drop(finance);
        // Upgrade, then Stripe replays the same $5 cumulative refund under the charge's own id.
        let fake = FakeStripe::new().await;
        let checkout = fixture.checkout(&fake).await;
        fake.link("pi_leg", &reference);
        let app = router(checkout.clone());
        let refund = json!({"id": "ch_leg", "payment_intent": "pi_leg", "amount": 2000,
                            "amount_refunded": 500, "refunded": false});
        for event in ["evt_leg1", "evt_leg2"] {
            assert_eq!(
                send(&app, "charge.refunded", event, refund.clone()).await,
                StatusCode::OK
            );
        }
        // The $5 was taken once: the migrated write-off stands for the replayed refund.
        let row = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT charged_back_micro_dollars, refunded_micro_dollars \
                 FROM finance.funding_lot WHERE payment_ref=$1",
                &[&reference],
            )
            .await
            .unwrap();
        assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (5_000_000, 0));
        // A later, larger total takes only the difference.
        let more = json!({"id": "ch_leg", "payment_intent": "pi_leg", "amount": 2000,
                          "amount_refunded": 800, "refunded": false});
        assert_eq!(
            send(&app, "charge.refunded", "evt_leg3", more).await,
            StatusCode::OK
        );
        let row = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT charged_back_micro_dollars, refunded_micro_dollars \
                 FROM finance.funding_lot WHERE payment_ref=$1",
                &[&reference],
            )
            .await
            .unwrap();
        assert_eq!(
            (row.get::<_, i64>(0), row.get::<_, i64>(1)),
            (5_000_000, 3_000_000)
        );
        fake.task.abort();
    })
    .await;
}

#[tokio::test]
async fn a_credit_whose_receipt_was_never_acknowledged_still_takes_a_later_stripe_refund() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 91, "pi_crash").await;
        // The ledger posted the purchase, then the host stopped before the receipt's own commit.
        fixture
            .connection()
            .await
            .client
            .execute("UPDATE hosted.stripe_checkout SET paid = false", &[])
            .await
            .unwrap();
        let refund = json!({"id": "ch_c", "payment_intent": "pi_crash", "amount": 2000,
                            "amount_refunded": 500, "refunded": false});
        assert_eq!(
            send(&app, "charge.refunded", "evt_crash", refund).await,
            StatusCode::OK
        );
        // The refund reached the lot, and the receipt now follows the ledger.
        assert_eq!(lot(fixture).await, (5_000_000, "active".to_owned()));
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
    })
    .await;
}

#[tokio::test]
async fn a_lot_whose_receipt_was_taken_in_test_mode_is_refused_by_the_ledger_under_any_key() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[95; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        let mut connection = fixture.connection().await;
        crate::runtime::mark_ledger_production(&mut connection.client)
            .await
            .expect_err("the test receipt blocks the mark");
        // Delete the receipt's test mode from view of the application check by marking directly:
        // the owner marks the ledger production while no lot exists yet.
        connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET is_test_mode = false",
                &[],
            )
            .await
            .unwrap();
        crate::runtime::mark_ledger_production(&mut connection.client)
            .await
            .expect("no test money");
        connection
            .client
            .execute("UPDATE hosted.stripe_checkout SET is_test_mode = true", &[])
            .await
            .unwrap();
        // The receipt now says test money, and the payment is posted under the live key `stripe`
        // as an older build did: the ledger itself still refuses it.
        assert_eq!(
            checkout
                .finance
                .post_unchecked_for_test(account(), "stripe", &created.checkout_id)
                .await
                .as_deref(),
            Some("DF001")
        );
        // A live key with no receipt on record is not known to be live: production refuses it.
        assert_eq!(
            checkout
                .finance
                .post_unchecked_for_test(account(), "stripe", &"ab".repeat(16))
                .await
                .as_deref(),
            Some("DF001")
        );
    })
    .await;
}

#[tokio::test]
async fn a_reversal_event_that_carries_no_amount_is_refused_never_read_as_zero() {
    with_fixture(async |fixture, fake| {
        let (_, _, app) = settled(fixture, fake, 96, "pi_noamount").await;
        let no_amount = json!({"id": "ch_na", "payment_intent": "pi_noamount", "refunded": true});
        assert_eq!(
            send(&app, "charge.refunded", "evt_na", no_amount).await,
            StatusCode::BAD_REQUEST
        );
        let dispute = json!({"id": "dp_na", "payment_intent": "pi_noamount", "status": "lost"});
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_na2", dispute).await,
            StatusCode::BAD_REQUEST
        );
    })
    .await;
}

#[tokio::test]
async fn ended_page_is_never_replayed_and_unissued_attempt_ends_instead_of_unknown() {
    use df_account_app::wire::Refusal;
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[97; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        // While the page is open the replay returns it.
        assert_eq!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[97; 16]).unwrap(),
                    None
                )
                .await,
            Ok(created.clone())
        );
        fixture
            .connection()
            .await
            .client
            .execute("UPDATE hosted.stripe_checkout SET expired = true", &[])
            .await
            .unwrap();
        // Once it expired, the same operation gets no dead address back.
        assert_eq!(
            checkout
                .create(
                    account(),
                    2000,
                    OperationId::from_bytes(&[97; 16]).unwrap(),
                    None
                )
                .await,
            Err(PortError::Refused(Refusal::CheckoutEnded))
        );
        // An attempt whose answer never reached us and whose window passed ends: the customer was
        // never given a page, so nothing can have been paid.
        let unissued = OperationId::from_bytes(&[98; 16]).unwrap();
        fixture
            .connection()
            .await
            .client
            .execute(
                "INSERT INTO hosted.checkout_provider(\
                 account_id,request_id,provider,amount_cents) VALUES($1,$2,'stripe',2000)",
                &[&&account().as_bytes()[..], &&unissued.as_bytes()[..]],
            )
            .await
            .unwrap();
        fixture
            .connection()
            .await
            .client
            .execute(
                "INSERT INTO hosted.stripe_checkout(\
                 operation_id,account_id,request_id,amount_cents,currency,is_test_mode,created_at\
                 ) \
                 VALUES($1,$2,$3,2000,'usd',true, clock_timestamp() - interval '30 hours')",
                &[
                    &&[0x44_u8; 16][..],
                    &&account().as_bytes()[..],
                    &&unissued.as_bytes()[..],
                ],
            )
            .await
            .unwrap();
        assert_eq!(
            checkout.create(account(), 2000, unissued, None).await,
            Err(PortError::Refused(Refusal::CheckoutEnded))
        );
        let id = CheckoutId::from_bytes(&[0x44_u8; 16]).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::Expired
        );
    })
    .await;
}

#[tokio::test]
async fn a_dispute_fact_is_durable_even_when_the_ledger_cannot_be_reached_after_it() {
    with_fixture(async |fixture, fake| {
        let (_, _, app) = settled(fixture, fake, 99, "pi_durable").await;
        // The same payment is posted a second time under the other ledger key, so reconciling
        // after the fact is recorded fails.
        let row = fixture
            .connection()
            .await
            .client
            .query_one("SELECT payment_ref FROM finance.funding_lot", &[])
            .await
            .unwrap();
        let payment: String = row.get(0);
        let checkout_for_ledger = fixture.checkout(fake).await;
        assert_eq!(
            checkout_for_ledger
                .finance
                .post_unchecked_for_test(account(), "stripe", &payment)
                .await,
            None
        );
        let dispute = json!({"id": "dp_dur", "payment_intent": "pi_durable", "amount": 2000,
                             "status": "needs_response"});
        let status = send(&app, "charge.dispute.created", "evt_dur", dispute).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        // The fact stayed: no rollback erased it, so the next settlement still sees the dispute.
        let facts: i64 = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(*) FROM hosted.checkout_dispute WHERE dispute_id='dp_dur'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(facts, 1);
    })
    .await;
}

#[tokio::test]
async fn disputes_that_name_their_payment_by_charge_or_expanded_intent_still_reach_the_receipt() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, app) = settled(fixture, fake, 100, "pi_shapes").await;
        // A null intent: Stripe is asked which payment the charge belongs to.
        fake.set_charge("ch_shape", "pi_shapes");
        let by_charge = json!({"id": "dp_s1", "payment_intent": null, "charge": "ch_shape",
                               "amount": 2000, "status": "needs_response"});
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_s1", by_charge).await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::OnHold);
        // An expanded intent object, and the status `prevented`, which lifts the hold.
        let prevented = json!({"id": "dp_s1", "payment_intent": {"id": "pi_shapes"},
                               "amount": 2000, "status": "prevented"});
        assert_eq!(
            send(&app, "charge.dispute.closed", "evt_s2", prevented).await,
            StatusCode::OK
        );
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::Paid);
        // A charge that is not one of ours is acknowledged and kept nowhere.
        let foreign = json!({"id": "dp_f", "payment_intent": null, "charge": "ch_other",
                             "amount": 2000, "status": "needs_response"});
        assert_eq!(
            send(&app, "charge.dispute.created", "evt_s3", foreign).await,
            StatusCode::OK
        );
    })
    .await;
}

#[tokio::test]
async fn the_sweep_finds_a_refund_and_a_dispute_whose_notifications_never_arrived() {
    with_fixture(async |fixture, fake| {
        let (checkout, created, _app) = settled(fixture, fake, 101, "pi_polled").await;
        fake.set_intent_state(
            "pi_polled",
            Some(("ch_polled", 500)),
            vec![json!({"id": "dp_polled", "amount": 2000, "status": "needs_response"})],
        );
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.stripe_checkout \
                 SET last_swept_at = clock_timestamp() - interval '2 hours', \
                 created_at = clock_timestamp() - interval '1 day'",
                &[],
            )
            .await
            .unwrap();
        checkout.sweep(10).await;
        // The refund is taken and the rest is held for the open dispute.
        assert_eq!(lot(fixture).await, (5_000_000, "frozen".to_owned()));
        assert_eq!(status_of(&checkout, &created).await, CheckoutStatus::OnHold);
    })
    .await;
}

#[tokio::test]
async fn unpaid_sessions_never_crowd_a_paid_receipt_out_of_the_sweep() {
    with_fixture(async |fixture, fake| {
        let (checkout, _created, _app) = settled(fixture, fake, 104, "pi_starved").await;
        // An abandoned page is asked after on every pass; it fills the whole batch.
        let abandoned = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[105; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        fake.set_session(&abandoned.checkout_id, "open", "unpaid", "pi_abandoned");
        fake.set_intent_state("pi_starved", Some(("ch_starved", 500)), vec![]);
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.stripe_checkout \
                 SET last_swept_at = clock_timestamp() - interval '2 hours', \
                 created_at = clock_timestamp() - interval '1 day'",
                &[],
            )
            .await
            .unwrap();
        checkout.sweep(1).await;
        // The refund whose notification never arrived is still found and taken.
        assert_eq!(lot(fixture).await, (5_000_000, "active".to_owned()));
    })
    .await;
}

#[tokio::test]
async fn a_paid_session_found_by_the_sweep_is_credited_net_of_what_was_already_taken_back() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        let created = checkout
            .create(
                account(),
                2000,
                OperationId::from_bytes(&[102; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        fake.set_session(&created.checkout_id, "complete", "paid", "pi_swept_net");
        // Stripe already refunded $5 and opened a dispute, and neither event reached us.
        fake.set_intent_state(
            "pi_swept_net",
            Some(("ch_swept_net", 500)),
            vec![json!({"id": "dp_swept", "amount": 2000, "status": "needs_response"})],
        );
        fixture
            .connection()
            .await
            .client
            .execute(
                "UPDATE hosted.stripe_checkout \
                 SET created_at = clock_timestamp() - interval '10 minutes'",
                &[],
            )
            .await
            .unwrap();
        checkout.sweep(10).await;
        // The credit was posted with the reversals already applied: never spendable in full.
        assert_eq!(lot(fixture).await, (5_000_000, "frozen".to_owned()));
        let id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            checkout.status(account(), id).await.unwrap().status,
            CheckoutStatus::OnHold
        );
    })
    .await;
}

#[tokio::test]
async fn a_refund_lifecycle_event_and_a_poll_lower_the_recorded_total() {
    with_fixture(async |fixture, fake| {
        let (_checkout, _created, app) = settled(fixture, fake, 103, "pi_lifecycle").await;
        let refund = json!({"id": "ch_l", "payment_intent": "pi_lifecycle", "amount": 2000,
                            "amount_refunded": 800, "refunded": false});
        assert_eq!(
            send(&app, "charge.refunded", "evt_l1", refund).await,
            StatusCode::OK
        );
        assert_eq!(total_of(fixture).await, 800);
        // One refund failed: Stripe's present reading, zero, replaces the recorded total, and a
        // refund event with no payment named at all is refused, not acknowledged unread.
        fake.set_charge("ch_l", "pi_lifecycle");
        fake.set_intent_state("pi_lifecycle", Some(("ch_l", 0)), vec![]);
        let failed = json!({"id": "re_1", "payment_intent": "pi_lifecycle", "charge": "ch_l",
                            "status": "failed"});
        assert_eq!(
            send(&app, "refund.failed", "evt_l2", failed).await,
            StatusCode::OK
        );
        assert_eq!(total_of(fixture).await, 0);
        let unnamed = json!({"id": "re_2", "status": "failed"});
        assert_eq!(
            send(&app, "refund.failed", "evt_l3", unnamed).await,
            StatusCode::BAD_REQUEST
        );
    })
    .await;
}

/// The recorded cumulative refund of the test charge, in cents.
async fn total_of(fixture: &Fixture) -> i64 {
    fixture
        .connection()
        .await
        .client
        .query_one(
            "SELECT amount_cents::bigint FROM hosted.checkout_refund WHERE refund_id = 'ch_l'",
            &[],
        )
        .await
        .unwrap()
        .get::<_, i64>(0)
}

#[tokio::test]
async fn development_checkout_completes_without_processor_secrets_and_webhooks_return_503() {
    with_fixture(async |fixture, fake| {
        let initial = fixture.checkout(fake).await;
        let dev = Checkout::configured(
            Profile::Development,
            fixture.connection().await,
            initial.finance.clone(),
            None,
            ORIGIN,
            df_customer::Tunables::default().policy(df_customer::ThrottleScope::CheckoutPerAccount),
        )
        .await
        .unwrap()
        .with_paypal(fixture.connection().await, None, ORIGIN)
        .unwrap();

        // Development profile offers dev checkout in test mode with zero processor secrets.
        let offers = dev.offers();
        assert!(offers.is_test_mode);
        assert_eq!(offers.methods.len(), 1);
        assert_eq!(offers.methods[0].id, Processor::DEVELOPMENT.name());

        // Creating and completing a development checkout credits once and replays idempotently.
        let created = dev
            .create(
                account(),
                2_000,
                OperationId::from_bytes(&[104; 16]).unwrap(),
                None,
            )
            .await
            .unwrap();
        assert!(created.redirect_url.starts_with("/app/dev/checkouts/"));
        let checkout_id = CheckoutId::from_hex(&created.checkout_id).unwrap();
        assert_eq!(
            dev.status(account(), checkout_id).await.unwrap().status,
            CheckoutStatus::Pending
        );
        dev.complete(account(), checkout_id).await.unwrap();
        assert_eq!(
            dev.status(account(), checkout_id).await.unwrap().status,
            CheckoutStatus::Paid
        );
        // Replaying completion must not double-credit the account.
        dev.complete(account(), checkout_id).await.unwrap();
        let row = fixture
            .connection()
            .await
            .client
            .query_one(
                "SELECT count(*), coalesce(sum(original_micro_dollars), 0)::bigint \
                 FROM finance.funding_lot WHERE processor = 'development'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            (row.get::<_, i64>(0), row.get::<_, i64>(1)),
            (1, 20_000_000)
        );

        // Payment webhook and return routes stay mounted and fail closed with 503 in dev mode.
        let app = super::router(dev);
        for request in [
            Request::post("/app/api/payments/stripe/webhook")
                .body(Body::from("{}"))
                .unwrap(),
            Request::post("/app/api/payments/paypal/webhook")
                .body(Body::from("{}"))
                .unwrap(),
            Request::get(format!(
                "/app/api/payments/paypal/return?checkout={}&token=O1",
                created.checkout_id
            ))
            .body(Body::empty())
            .unwrap(),
        ] {
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    })
    .await;
}

#[tokio::test]
async fn checkout_creation_refuses_when_balance_and_pending_exceed_fincen_cap() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;

        // First checkout for $490.00 (49_000 cents) is under the $500.00 pilot cap.
        let op1 = OperationId::from_bytes(&[105; 16]).unwrap();
        let created = checkout.create(account(), 49_000, op1, None).await.unwrap();

        // A second checkout for $15.00 pushes pending + new to $505.00 > $500.00 -> refused.
        let op2 = OperationId::from_bytes(&[106; 16]).unwrap();
        assert_eq!(
            checkout.create(account(), 1_500, op2, None).await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange
            ))
        );

        // Exact remaining $10.00 ($490 + $10 = $500.00) is admitted.
        let op3 = OperationId::from_bytes(&[107; 16]).unwrap();
        checkout.create(account(), 1_000, op3, None).await.unwrap();

        // Any further new checkout ($5.00) is refused.
        let op4 = OperationId::from_bytes(&[108; 16]).unwrap();
        assert_eq!(
            checkout.create(account(), 500, op4, None).await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange
            ))
        );

        // Replaying an already-issued checkout still succeeds without being blocked by the cap.
        assert_eq!(
            checkout.create(account(), 49_000, op1, None).await.unwrap(),
            created
        );
    })
    .await;
}

#[tokio::test]
async fn checkout_balance_cap_counts_frozen_account_reserved_and_held_back_liabilities() {
    with_fixture(async |fixture, fake| {
        let checkout = fixture.checkout(fake).await;
        // Post a $490.00 purchase and then move its lot into 2140 (disputed/frozen).
        let op_seed = OperationId::from_bytes(&[109; 16]).unwrap();
        let seed_ref = df_commerce::finance_ids::hex(op_seed.as_bytes());
        checkout
            .finance
            .purchase(account(), 49_000, &seed_ref)
            .await
            .unwrap();
        checkout
            .finance
            .open_dispute_for_test("development", &seed_ref, "dp_cap_2140", 490_000_000)
            .await;

        // Even though 2110 available is $0, the $490 in 2140 counts toward the $500 pilot cap.
        let op_over = OperationId::from_bytes(&[110; 16]).unwrap();
        assert_eq!(
            checkout.create(account(), 1_500, op_over, None).await,
            Err(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange
            ))
        );

        // Exact remaining $10.00 ($490 + $10 = $500.00) is admitted.
        let op_exact = OperationId::from_bytes(&[111; 16]).unwrap();
        checkout
            .create(account(), 1_000, op_exact, None)
            .await
            .unwrap();

        // Also verify 2150 (account-reserved) and 2160 (held-back) are included in the
        // authoritative liability query and cap check inside a transaction (rolled back before
        // deferred draft-reservation/lot-conservation triggers run at commit).
        let mut connection = fixture.connection().await;
        let tx = connection.client.transaction().await.unwrap();
        let lot_id: Vec<u8> = tx
            .query_one(
                "SELECT lot_id FROM finance.funding_lot WHERE payment_ref = $1",
                &[&seed_ref],
            )
            .await
            .unwrap()
            .get(0);
        tx.execute(
            "UPDATE finance.account_balance b SET natural_micro_dollars = 0 \
             FROM finance.account_key k \
             WHERE b.key_id = k.key_id AND k.lot_id = $1 AND k.code = 2140",
            &[&lot_id],
        )
        .await
        .unwrap();
        for code in [2150_i16, 2160_i16] {
            let key_id: i64 = tx
                .query_one(
                    "INSERT INTO finance.account_key (code, currency, payer_account_id, lot_id) \
                     VALUES ($1, 'USD', $2, $3) RETURNING key_id",
                    &[&code, &&account().as_bytes()[..], &lot_id],
                )
                .await
                .unwrap()
                .get(0);
            tx.execute(
                "UPDATE finance.account_balance SET natural_micro_dollars = 245000000 \
                 WHERE key_id = $1",
                &[&key_id],
            )
            .await
            .unwrap();
        }
        let (liability, pending) = processor::account_exposure_micro_usd(&tx, account())
            .await
            .unwrap();
        // $0 (2110) + $0 (2140) + $245 (2150) + $245 (2160) = $490 liability, plus $10 pending.
        assert_eq!(liability, 490_000_000);
        assert_eq!(pending, 10_000_000);
        assert!(matches!(
            processor::require_within_balance_cap(&tx, account(), 500).await,
            Err(provider::Error::BalanceCapExceeded)
        ));
        tx.rollback().await.unwrap();
    })
    .await;
}
