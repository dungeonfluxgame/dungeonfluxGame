//! Owns account background tasks, PG connectors and HTTP serving for the hosted portal.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{Form, Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, Redirect},
    routing::get,
};

use df_customer::{
    BuiltInCommonPasswords, CustomerConfig, CustomerService, DevOutbox, HashingParameters,
    IdentitySource, ServiceTasks, SystemClock, Tunables,
};
use df_persistence::{
    account_closure::TimeoutPolicy,
    account_store::{AccountStoreOpenError, PostgresAccountStore, previous_release_running},
};
use df_portal::{
    PortalOrigin,
    app_api::guard::{GuardState, SignedIn},
};

use crate::{
    config::{Config, Identity, Mail, Profile},
    database::{Connection, Connector},
    mail::Sender,
    ports::HostedPorts,
};

/// Startup failure classes are safe to print; provider and database credentials are never retained.
#[derive(Debug)]
pub enum OpenError {
    Database,
    Migration(i32),
    AccountStore,
    CampaignStore,
    Identity,
    Mail,
    Customer,
    Origin,
    /// `DF_TABLE_DOMAIN` is not a host that may serve tables (no registrable domain, not ASCII,
    /// or the same registrable domain as the portal).
    TableOrigin,
    Random,
    Bundle,
    Port,
    DraftImages,
    /// `content/adventures.json` did not validate.
    Catalog,
    /// A production profile found test-mode or sandbox credit in its ledger; it must not serve
    /// until that credit is removed, because it would be spendable against production tables.
    TestCreditInProductionLedger,
    /// A session of a previous release is still connected: it must be stopped before this release
    /// migrates or serves (`planning/versioning-policy.md` 5.4).
    PreviousReleaseRunning,
}

#[derive(Clone)]
struct Development {
    service: CustomerService<PostgresAccountStore, Sender>,
    ports: Arc<HostedPorts>,
    origin: Arc<str>,
}

impl GuardState for Development {
    fn origin(&self) -> &str {
        &self.origin
    }
    async fn authenticate(
        &self,
        token: &str,
    ) -> Result<Option<df_customer::Authenticated>, df_customer::ServiceError> {
        self.service.authenticate(token).await
    }
}

/// How long a table action still running at shutdown is given to finish before it is cancelled
/// (and recorded as abandoned).
const TABLE_SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Maximum runtime PostgreSQL connections `Hosted::open()` may allocate concurrently under the
/// `df_portal_runtime` role's `CONNECTION LIMIT 16`, leaving at least 2 spare connections
/// (`deploy/demo/README.md`).
///
/// Worst-case concurrent connection budget:
/// - `accounts` (`PostgresAccountStore`): `ACCOUNT_POOL_SIZE` (3)
/// - `campaign_store` (`PgCampaignStore`: write + read pools): `CAMPAIGN_STORE_POOL_SIZE * 2` (2)
/// - `finance` (`Finance` pool): `database::SECONDARY_POOL_SIZE` (2)
/// - `db_pool` (checkout, sessions, funding feed, account records, `ReadinessProbe`):
///   `database::DEFAULT_POOL_SIZE` (3)
/// - `HostFundingPool` (`campaign_funding::Funding`): `HOST_FUNDING_POOL_SIZE` (1)
/// - `operators` (`PostgresOperatorStore`): `OPERATOR_STORE_CONNECTIONS` (1)
/// - `support_worker` (optional mailbox ingest): `SUPPORT_WORKER_CONNECTIONS` (1)
///
/// Total = 13 <= 14.
const MAX_RUNTIME_DB_CONNECTIONS: usize = 14;
const ACCOUNT_POOL_SIZE: usize = 3;
const CAMPAIGN_STORE_POOL_SIZE: usize = 1;
const HOST_FUNDING_POOL_SIZE: usize = 1;
const OPERATOR_STORE_CONNECTIONS: usize = 1;
const SUPPORT_WORKER_CONNECTIONS: usize = 1;
const TOTAL_RUNTIME_DB_CONNECTIONS: usize = ACCOUNT_POOL_SIZE
    + (CAMPAIGN_STORE_POOL_SIZE * 2)
    + crate::database::SECONDARY_POOL_SIZE
    + crate::database::DEFAULT_POOL_SIZE
    + HOST_FUNDING_POOL_SIZE
    + OPERATOR_STORE_CONNECTIONS
    + SUPPORT_WORKER_CONNECTIONS;
const _: () = assert!(TOTAL_RUNTIME_DB_CONNECTIONS <= MAX_RUNTIME_DB_CONNECTIONS);

/// An opened composition. Dropping it cancels account workers and drops PG pools/drivers.
pub struct Hosted {
    app: Router,
    listen: SocketAddr,
    tasks: ServiceTasks,
    /// The table actions the portal runs; ended, with a bounded grace, before the rest.
    table_tasks: Arc<df_portal::app_api::TableTasks>,
    support_worker: Option<(crate::support_ingest::WorkerHandle, crate::database::Driver)>,
    _trial_worker: crate::finance::TrialWorker,
    _export_preparer: crate::account_records::ExportPreparer,
    _sweep_worker: crate::checkout::SweepWorker,
    telemetry: Arc<crate::telemetry::HostedTelemetry>,
}

/// The owner-tunable portal values from `content/portal.json` (relative to the working directory,
/// like the customer price file). An unreadable file falls back to the built-in defaults and is
/// named in a `SETTING` audit line, exactly as a malformed file is.
async fn portal_tunables(path: &std::path::Path) -> Tunables {
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(_) => {
            df_observe::record_audit_line(
                "hosted.portal_config_unreadable",
                "HOSTED portal_config_unreadable; using built-in limits".to_owned(),
            );
            String::new()
        }
    };
    Tunables::parse(&text).0
}

/// Checks the ledger holds no test-mode money and marks it production, as one step, through
/// `hosted.mark_ledger_production()` (the table refuses any other writer). The mark is taken first:
/// its row lock waits for every in-flight test-mode write (each holds the row FOR SHARE until it
/// commits) and refuses every later one (`hosted.refuse_test_money`, a trigger on both receipt
/// tables and on `finance.funding_lot`, so no process, older binary or direct posting goes around
/// it). The check then sees all test money ever committed; if it finds any, the transaction ends
/// without the mark.
pub(crate) async fn mark_ledger_production(
    client: &mut tokio_postgres::Client,
) -> Result<(), OpenError> {
    let transaction = client
        .transaction()
        .await
        .map_err(|_| OpenError::Database)?;
    // The mark is written by the definer function alone: the runtime role cannot write the table.
    transaction
        .execute("SELECT hosted.mark_ledger_production()", &[])
        .await
        .map_err(|error| {
            // Only the database's own refusal means test money is there; a failed call (a lost
            // connection, a missing privilege) is a database failure, not a verdict on the ledger.
            if error.code().is_some_and(|code| code.code() == "DF001") {
                OpenError::TestCreditInProductionLedger
            } else {
                OpenError::Database
            }
        })?;
    refuse_test_credit(&transaction).await?;
    transaction
        .commit()
        .await
        .map_err(|_| OpenError::Database)?;
    Ok(())
}

/// Refuses to serve production when the database holds test-mode money: allocation draws on a
/// payer's lots without a mode filter, so production must never share a ledger with it. The check
/// goes by what was recorded, not by ledger key names: any receipt of either processor recorded in
/// test mode (paid or not, so an unacknowledged posting is caught too), any development checkout
/// that was paid, and any lot posted under a test, sandbox or development processor key.
pub(crate) async fn refuse_test_credit(
    client: &impl tokio_postgres::GenericClient,
) -> Result<(), OpenError> {
    const RECEIPTS: &str = "SELECT EXISTS(SELECT 1 FROM hosted.stripe_checkout WHERE is_test_mode) \
        OR EXISTS(SELECT 1 FROM hosted.paypal_checkout WHERE is_test_mode) \
        OR EXISTS(SELECT 1 FROM finance.funding_lot \
                  WHERE processor = 'development' OR processor ~ '_(test|sandbox)$' \
                      OR (processor IN ('stripe','paypal') AND (payment_ref !~ '^[0-9a-f]{32}$' \
                          OR (NOT EXISTS(SELECT 1 FROM hosted.stripe_checkout c \
                                         WHERE c.operation_id = decode(CASE WHEN \
                                         payment_ref ~ '^[0-9a-f]{32}$' THEN payment_ref END,\
                                         'hex')) \
                              AND NOT EXISTS(SELECT 1 FROM hosted.paypal_checkout c \
                                             WHERE c.operation_id = decode(CASE WHEN \
                                             payment_ref ~ '^[0-9a-f]{32}$' THEN payment_ref END,\
                                             'hex'))))))";
    let database = |_| OpenError::Database;
    let mut found: bool = client
        .query_one(RECEIPTS, &[])
        .await
        .map_err(database)?
        .try_get(0)
        .map_err(database)?;
    let has_development: bool = client
        .query_one(
            "SELECT to_regclass('hosted.development_receipt') IS NOT NULL",
            &[],
        )
        .await
        .map_err(database)?
        .try_get(0)
        .map_err(database)?;
    if has_development && !found {
        found = client
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM hosted.development_receipt WHERE paid)",
                &[],
            )
            .await
            .map_err(database)?
            .try_get(0)
            .map_err(database)?;
    }
    if found {
        df_observe::record_audit_line(
            "hosted.test_credit_in_production",
            "HOSTED test_credit_in_production".to_owned(),
        );
        return Err(OpenError::TestCreditInProductionLedger);
    }
    Ok(())
}

impl Hosted {
    pub async fn open(config: Config) -> Result<Self, OpenError> {
        if !config.bundle.join("index.html").is_file() {
            return Err(OpenError::Bundle);
        }
        let telemetry = crate::telemetry::HostedTelemetry::open(config.telemetry_dir.as_deref());
        let (accounts, campaign_store) = open_stores(&config).await?;
        telemetry.record_db_outcome(true);
        let payment_mode = match (&config.stripe, &config.paypal, config.profile) {
            (Some(_), Some(_), _) => "stripe+paypal",
            (Some(_), None, _) => "stripe",
            (None, Some(_), _) => "paypal",
            (None, None, Profile::Development) => "development",
            (None, None, _) => "unconfigured",
        };
        let mut finance_connection = Connection::open(&config.database, &config.transport)
            .await
            .map_err(|_| OpenError::Database)?;
        crate::finance::publish_customer_prices(
            &mut finance_connection.client,
            &config.customer_prices,
        )
        .await
        .map_err(|_| {
            df_observe::record_audit_line(
                "hosted.customer_prices_failed",
                "SPEND customer_prices_failed".to_owned(),
            );
            OpenError::Port
        })?;
        if config.profile == Profile::Production {
            mark_ledger_production(&mut finance_connection.client).await?;
        }
        let reconnect_to = (config.database.clone(), config.transport.clone());
        let finance = crate::finance::Finance::new(finance_connection, accounts.clone())
            .map_err(|_| OpenError::Port)?
            .with_pool(
                crate::database::SECONDARY_POOL_SIZE,
                Arc::new(move || {
                    let (database, transport) = reconnect_to.clone();
                    Box::pin(async move { Connection::open(&database, &transport).await })
                }),
            );
        let trial_worker = finance.spawn_trial_worker(std::time::Duration::from_secs(30));
        let tunables = portal_tunables(&config.portal_config).await;
        let db_pool = crate::database::Pool::open(
            config.database.clone(),
            config.transport.clone(),
            crate::database::DEFAULT_POOL_SIZE,
        )
        .await
        .map_err(|_| OpenError::Database)?;
        let checkout = crate::checkout::Checkout::configured(
            config.profile,
            db_pool.clone(),
            finance.clone(),
            config.stripe,
            &config.origin,
            tunables.policy(df_customer::ThrottleScope::CheckoutPerAccount),
        )
        .await
        .map_err(|_| OpenError::Port)?
        .with_paypal(db_pool.clone(), config.paypal, &config.origin)
        .map_err(|_| OpenError::Port)?;
        let catalog = df_campaign::catalog::AdventureCatalog::load(&config.adventure_catalog)
            .map_err(|error| {
                df_observe::record_audit_line(
                    "hosted.adventure_catalog_invalid",
                    format!("SESSION adventure_catalog_invalid cause={error}"),
                );
                OpenError::Catalog
            })?;
        // A catalog the service could not play, or whose pictures are not in the bundle it serves,
        // is refused here (the bundle build publishes them from the same catalog).
        catalog
            .ensure_playable(df_campaign::config::Tunables::default().maximum_seats)
            .and_then(|()| catalog.check_published(&config.bundle))
            .map_err(|error| {
                df_observe::record_audit_line(
                    "hosted.adventure_catalog_invalid",
                    format!("SESSION adventure_catalog_unplayable_or_missing_asset cause={error}"),
                );
                OpenError::Catalog
            })?;
        // Campaign storage is optional: the media catalog is opened on first use and reopened
        // after a failure, so a runtime login without read access (or a database that is down)
        // never stops startup and a later fix is picked up without a restart.
        let storage = crate::campaign_media::Storage::new(
            config.campaign_storage,
            crate::campaign_media::PostgresSource {
                config: config.database.clone(),
                transport: config.transport.clone(),
            },
        );
        let campaigns = Arc::new(crate::campaigns::Campaigns::new(
            campaign_store,
            crate::campaign_accounts::Accounts::from_accounts(accounts.clone()),
            config.campaign_keys,
            crate::campaign_sessions::Sessions::new(db_pool.clone()),
            crate::campaign_funding::Funding::open_pooled(
                db_pool.clone(),
                config.database.clone(),
                config.transport.clone(),
                HOST_FUNDING_POOL_SIZE,
            )
            .await
            .map_err(|_| OpenError::Database)?,
            catalog,
            storage,
        ));
        let sessions = tunables.sessions;
        let staff_accounts = accounts.clone();
        let is_local_identity = matches!(config.identity, Identity::Local);
        let mail = mail_sender(config.mail).await?;
        let dev_outbox = if config.profile == Profile::Development {
            match &mail {
                Sender::Outbox(outbox) => Some(Arc::clone(outbox)),
                Sender::Resend { .. } => None,
            }
        } else {
            None
        };
        let dev_allow_local_passwords_on_https =
            config.profile == Profile::Development && config.dev_allow_local_passwords_on_https;
        let (service, tasks) = start_accounts(
            config.hosts,
            config.identity,
            mail,
            accounts,
            tunables,
            dev_allow_local_passwords_on_https,
        )
        .await?;
        if config.profile == Profile::Development
            && is_local_identity
            && let (Some(dev_account), Some(outbox)) =
                (config.dev_accounts.as_ref(), dev_outbox.as_ref())
        {
            ensure_dev_account(&service, outbox, &dev_account.email, &dev_account.password).await;
        }
        // Retention asks finance before closing out an account (admin controls section 6).
        service.connect_money_hold(Arc::new(df_portal::app_api::ports::FinanceMoneyHold(
            finance.clone(),
        )));
        let drafts = crate::draft_composition::open(
            config.drafts,
            &config.transport,
            sessions,
            service.clone(),
        )
        .await
        .map_err(|_| OpenError::DraftImages)?;
        let sweep_worker = checkout.spawn_sweep(std::time::Duration::from_secs(30));
        let table_origin = match &config.table_domain {
            Some(domain) => df_portal::app_api::TableOrigin::configured(domain, &config.origin)
                .map_err(|_| OpenError::TableOrigin)?,
            None => df_portal::app_api::TableOrigin::none(),
        };
        let assets = crate::account_records::Assets::new(db_pool.clone());
        let extras = crate::account_records::Extras::new(db_pool.clone());
        extras.connect_readers(finance.clone(), assets.clone());
        let export_preparer = extras.spawn_preparer(std::time::Duration::from_secs(30));
        finance.connect_campaigns(&campaigns);
        campaigns.connect_finance(finance.clone());
        let ports = Arc::new(HostedPorts {
            finance,
            placement: crate::table_placement_stub::HostedPlacement::new(Arc::clone(&campaigns)),
            campaigns,
            checkout,
            assets,
            extras,
            operators: crate::operators::HostedOperators::new(
                staff_accounts,
                df_persistence::operator_store::PostgresOperatorStore::open(
                    config.database.clone(),
                    config.transport.clone(),
                )
                .await
                .map_err(|_| OpenError::AccountStore)?,
                config.operator_seal_keys.clone(),
                crate::operators::load_staff_roles(&config.staff_roles),
            ),
            unavailable: crate::ports::Refusing,
        });
        let payments = crate::checkout::router(ports.checkout.clone());
        let portal_origin = PortalOrigin::parse(&config.origin).map_err(|_| OpenError::Origin)?;
        let (portal, table_tasks) = if config.profile == Profile::Development
            && (config.dev_accounts.is_some() || dev_outbox.is_some())
        {
            let dev_sign_in = config
                .dev_accounts
                .map(|account| {
                    vec![df_account_app::wire::DevSignIn {
                        label: account.label,
                        email: account.email,
                        password: account.password,
                    }]
                })
                .unwrap_or_default();
            let api_state = df_portal::app_api::AppApiState::new(
                service.clone(),
                portal_origin,
                Arc::clone(&ports),
            )
            .with_table_origin(table_origin)
            .with_dev_auth(dev_sign_in, dev_outbox);
            let tasks = api_state.table_tasks();
            (df_portal::app_api::router(api_state, config.bundle), tasks)
        } else {
            df_portal::app_api::compose(
                service.clone(),
                portal_origin,
                Arc::clone(&ports),
                table_origin,
                config.bundle,
            )
        };
        let mut app = portal.merge(payments).merge(drafts);
        if config.profile == Profile::Development {
            app = app.merge(
                Router::new()
                    .route(
                        "/app/dev/checkouts/{checkout}",
                        get(checkout_page).post(pay),
                    )
                    .with_state(Development {
                        service,
                        ports,
                        origin: Arc::from(config.origin),
                    }),
            );
        }
        let readiness = ReadinessProbe { pool: db_pool };
        app = app
            .route(
                "/app/healthz",
                get(|| async { axum::Json(serde_json::json!({ "status": "ok" })) }),
            )
            .route("/app/readyz", get(readyz).with_state(readiness))
            .layer(axum::Extension(df_portal::ClientAddressPolicy {
                proxies: config.proxies,
            }));
        app = crate::accounts_gate::apply(app, config.accounts_open);
        app = app.layer(axum::middleware::from_fn(private_headers)).layer(
            axum::middleware::from_fn_with_state(Arc::clone(&telemetry), crate::telemetry::observe),
        );
        df_observe::record_audit_line(
            "hosted.composed",
            format!(
                "HOSTED composed accounts=postgres finance=postgres campaigns=postgres \
                 payments={payment_mode}"
            ),
        );
        // Support ingest worker: only when the mailbox env names are configured.
        // The handle and its connection driver are owned here and abort on drop.
        let support_worker = match Connection::open(&config.database, &config.transport).await {
            Ok(connection) => {
                let crate::database::Connection { client, driver } = connection;
                let store =
                    std::sync::Arc::new(df_persistence::support_store::SupportStore::new(client));
                crate::support_ingest::from_env(store).map(|worker| {
                    let interval_s: u64 = std::env::var("DF_SUPPORT_INGEST_INTERVAL_S")
                        .ok()
                        .and_then(|value| value.parse().ok())
                        .filter(|seconds: &u64| *seconds >= 30)
                        .unwrap_or(300);
                    (
                        crate::support_ingest::spawn(
                            worker,
                            std::time::Duration::from_secs(interval_s),
                        ),
                        driver,
                    )
                })
            }
            Err(_) => None,
        };
        if support_worker.is_none() {
            df_observe::record_audit_line(
                "hosted.support_ingest_disabled",
                "HOSTED support_ingest disabled (mailbox not configured)".to_owned(),
            );
        }
        Ok(Self {
            app,
            listen: config.listen,
            tasks,
            table_tasks,
            support_worker,
            _trial_worker: trial_worker,
            _export_preparer: export_preparer,
            _sweep_worker: sweep_worker,
            telemetry,
        })
    }

    pub fn router(&self) -> Router {
        self.app.clone()
    }

    pub async fn shutdown(self) {
        self.table_tasks.shutdown(TABLE_SHUTDOWN_GRACE).await;
        if let Some((worker, _driver)) = self.support_worker {
            worker.shutdown().await;
        }
        self.telemetry.shutdown();
        self.tasks.shutdown().await;
    }

    pub async fn serve(self) -> std::io::Result<()> {
        let listener = tokio::net::TcpListener::bind(self.listen).await?;
        df_observe::record_audit_line(
            "hosted.listening",
            format!("HOSTED listening address={}", self.listen),
        );
        #[cfg(unix)]
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let result = axum::serve(
            listener,
            self.app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            #[cfg(unix)]
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
            #[cfg(not(unix))]
            {
                let _signal = tokio::signal::ctrl_c().await;
            }
        })
        .await;
        self.table_tasks.shutdown(TABLE_SHUTDOWN_GRACE).await;
        self.tasks.shutdown().await;
        result
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PaymentForm {
    csrf: String,
}

async fn checkout_page(
    State(state): State<Development>,
    SignedIn(caller): SignedIn,
    Path(checkout): Path<String>,
) -> Result<Html<String>, StatusCode> {
    use df_portal::app_api::ports::CheckoutPort;
    let id = df_types::CheckoutId::from_hex(&checkout).map_err(|_| StatusCode::NOT_FOUND)?;
    let view = state
        .ports
        .checkout
        .status(caller.account.id, id)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let csrf = caller.csrf.form_token(df_account_app::wire::CSRF_FORM);
    Ok(Html(format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <title>Development checkout</title><h1>Test payment</h1>\
         <p>No real payment will be taken. Add {} cents of test credit.</p>\
         <form method=\"post\"><input type=\"hidden\" name=\"csrf\" value=\"{}\">\
         <button type=\"submit\">Pay test credit</button></form></html>",
        view.amount_cents, csrf
    )))
}

async fn pay(
    State(state): State<Development>,
    SignedIn(caller): SignedIn,
    Path(checkout): Path<String>,
    headers: HeaderMap,
    Form(form): Form<PaymentForm>,
) -> Result<Redirect, StatusCode> {
    let origin = headers.get("origin").and_then(|value| value.to_str().ok());
    let site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if origin != Some(&state.origin)
        || site != Some("same-origin")
        || !caller
            .csrf
            .accepts(df_account_app::wire::CSRF_FORM, &form.csrf)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let id = df_types::CheckoutId::from_hex(&checkout).map_err(|_| StatusCode::NOT_FOUND)?;
    state
        .ports
        .checkout
        .complete(caller.account.id, id)
        .await
        .map_err(|error| match error {
            df_portal::app_api::ports::PortError::NotFound => StatusCode::NOT_FOUND,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    Ok(Redirect::to(&format!(
        "/app/credit/return?checkout={checkout}"
    )))
}

#[path = "google.rs"]
mod google;

/// The configured mail sender (the dev outbox, or Resend).
pub(crate) async fn mail_sender(mail: Mail) -> Result<Sender, OpenError> {
    Ok(match mail {
        Mail::Outbox(path) => {
            Sender::Outbox(DevOutbox::open(path).await.map_err(|_| OpenError::Mail)?)
        }
        Mail::Resend(key) => Sender::resend(key).map_err(|_| OpenError::Mail)?,
    })
}

async fn start_accounts(
    hosts: df_customer::HostConfig,
    identity: Identity,
    mail: Sender,
    accounts: PostgresAccountStore,
    tunables: Tunables,
    dev_allow_local_passwords_on_https: bool,
) -> Result<(CustomerService<PostgresAccountStore, Sender>, ServiceTasks), OpenError> {
    let google_hosts = hosts.clone();
    let google_accounts = accounts.clone();
    let identity = match identity {
        Identity::Local => IdentitySource::local_passwords(),
        Identity::WorkOs { client_id, api_key } => {
            IdentitySource::provider(df_workos::WorkOsIdentity::new(
                df_workos::ReqwestTransport::new(
                    df_workos::WorkOsEndpoint::Production,
                    Duration::from_secs(9),
                )
                .map_err(|_| OpenError::Identity)?,
                df_workos::WorkOsConfig::new(&client_id, api_key, &hosts)
                    .map_err(|_| OpenError::Identity)?,
            ))
        }
    };
    let (service, tasks) = CustomerService::start(
        CustomerConfig {
            hosts,
            identity,
            tunables,
            hashing: HashingParameters::PRODUCTION,
            maximum_concurrent_hashes: 2,
            hash_permit_wait: Duration::from_secs(5),
            provider_signup_floor: Duration::from_secs(2),
            dev_allow_local_passwords_on_https,
        },
        accounts,
        mail,
        Arc::new(SystemClock),
        Arc::new(BuiltInCommonPasswords),
    )
    .await
    .map_err(|_| OpenError::Customer)?;
    Ok((
        google::configure(service, google_accounts, &google_hosts)
            .map_err(|_| OpenError::Identity)?,
        tasks,
    ))
}

/// Idempotently seeds and verifies the configured development sign-in account using the local
/// outbox so alpha testers can sign in immediately after a fresh boot. Never called outside
/// `Profile::Development`.
async fn ensure_dev_account(
    service: &CustomerService<PostgresAccountStore, Sender>,
    outbox: &DevOutbox,
    email: &str,
    password: &str,
) {
    use df_customer::{
        Client, DeviceLabel, LoginOutcome, MailPurpose, SignupForm, SignupOutcome,
        VerifyWithPasswordOutcome,
    };

    let client = Client {
        ip: Some(std::net::IpAddr::from([127, 0, 0, 1])),
        device: DeviceLabel::Unknown,
    };
    let already_pending_verification = match service.login(email, password, client).await {
        Ok(LoginOutcome::SignedIn(issued)) => {
            if let Ok(Some(auth)) = service.authenticate(&issued.token.text()).await {
                let _ = service.logout(&auth, client).await;
            }
            return;
        }
        Ok(LoginOutcome::Refused) => false,
        Ok(LoginOutcome::VerificationRequired) => true,
        Ok(LoginOutcome::Throttled) | Err(_) => {
            df_observe::record_audit_line(
                "hosted.dev_account_seed_skipped",
                "HOSTED dev_account_seed_skipped reason=login_unavailable".to_owned(),
            );
            return;
        }
    };

    let min_sequence = if already_pending_verification {
        0
    } else {
        outbox
            .index()
            .await
            .ok()
            .and_then(|entries| entries.last().map(|entry| entry.sequence))
            .unwrap_or(0)
    };
    let Ok(operation) = service.new_operation() else {
        return;
    };
    let form = SignupForm {
        email,
        password,
        operation,
        adult_attested: true,
        terms_version: df_account_app::wire::CURRENT_TERMS_VERSION.to_owned(),
    };
    let Ok(SignupOutcome::CheckYourEmail) = service.signup(form, client).await else {
        df_observe::record_audit_line(
            "hosted.dev_account_seed_skipped",
            "HOSTED dev_account_seed_skipped reason=signup_not_accepted".to_owned(),
        );
        return;
    };

    let normalized = email.trim().to_ascii_lowercase();
    let expected_purpose = MailPurpose::VerifyEmail.label();
    let mut token = None;
    for attempt in 0..30 {
        if let Ok(entries) = outbox.index().await {
            for entry in entries.into_iter().rev() {
                if entry.sequence <= min_sequence {
                    break;
                }
                let Ok(Some(raw)) = outbox.message(entry.sequence).await else {
                    continue;
                };
                if let Some((headers, body)) = raw
                    .split_once("\n\n")
                    .or_else(|| raw.split_once("\r\n\r\n"))
                {
                    let purpose_ok = headers.lines().any(|line| {
                        line.strip_prefix("X-DungeonFlux-Purpose:")
                            .is_some_and(|value| value.trim() == expected_purpose)
                    });
                    let to_ok = headers.lines().any(|line| {
                        line.strip_prefix("To:")
                            .is_some_and(|value| value.trim().eq_ignore_ascii_case(&normalized))
                    });
                    if purpose_ok
                        && to_ok
                        && let Some((_, rest)) = body.split_once("#token=")
                    {
                        let candidate: String =
                            rest.chars().take_while(char::is_ascii_hexdigit).collect();
                        if !candidate.is_empty() {
                            token = Some(candidate);
                            break;
                        }
                    }
                }
            }
        }
        if token.is_some() {
            break;
        }
        if attempt + 1 < 30 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    let Some(token) = token else {
        df_observe::record_audit_line(
            "hosted.dev_account_seed_skipped",
            "HOSTED dev_account_seed_skipped reason=verify_token_not_found".to_owned(),
        );
        return;
    };

    if let Ok(VerifyWithPasswordOutcome::Verified(issued)) = service
        .verify_email_and_set_password(&token, password, password, client)
        .await
    {
        if let Ok(Some(auth)) = service.authenticate(&issued.token.text()).await {
            let _ = service.logout(&auth, client).await;
        }
        df_observe::record_audit_line(
            "hosted.dev_account_seeded",
            "HOSTED dev_account_seeded status=verified".to_owned(),
        );
    }
}

async fn open_stores(
    config: &Config,
) -> Result<(PostgresAccountStore, crate::campaign_store::PgCampaignStore), OpenError> {
    let timeout = if config.profile == Profile::Development {
        TimeoutPolicy::NotChecked
    } else {
        TimeoutPolicy::AtMostMs(10_000)
    };
    if timeout != TimeoutPolicy::NotChecked {
        for login in std::iter::once(&config.database).chain(config.migrate_database.as_ref()) {
            if previous_release_running(login, &config.transport)
                .await
                .map_err(|_| OpenError::AccountStore)?
            {
                return Err(OpenError::PreviousReleaseRunning);
            }
        }
    }
    let accounts = PostgresAccountStore::open(
        config
            .migrate_database
            .clone()
            .unwrap_or_else(|| config.database.clone()),
        config.transport.clone(),
        2,
        timeout,
    )
    .await
    .map_err(|error| match error {
        AccountStoreOpenError::PreviousReleaseRunning => OpenError::PreviousReleaseRunning,
        _ => OpenError::AccountStore,
    })?;
    if let Some(migrator) = &config.migrate_database {
        let mut connection = Connection::open(migrator, &config.transport)
            .await
            .map_err(|_| OpenError::Database)?;
        crate::database::migrate_with_prices(&mut connection, &config.customer_prices)
            .await
            .map_err(database_error)?;
    }
    drop(accounts);
    let connector = Connector {
        config: config.database.clone(),
        transport: config.transport.clone(),
    };
    let campaign_store = crate::campaign_store::PgCampaignStore::open(
        Box::new(connector.clone()),
        Box::new(connector),
        CAMPAIGN_STORE_POOL_SIZE,
        df_campaign::config::Tunables::default(),
        if config.profile == Profile::Development {
            crate::campaign_store::TimeoutPolicy::NotChecked
        } else {
            crate::campaign_store::TimeoutPolicy::Enforced
        },
    )
    .await
    .map_err(|_| OpenError::CampaignStore)?;
    let accounts = PostgresAccountStore::open(
        config.database.clone(),
        config.transport.clone(),
        ACCOUNT_POOL_SIZE,
        timeout,
    )
    .await
    .map_err(|error| match error {
        AccountStoreOpenError::PreviousReleaseRunning => OpenError::PreviousReleaseRunning,
        _ => OpenError::AccountStore,
    })?
    .with_email_grant_key(Arc::new(df_customer::EmailGrantKey::new(
        config.trial_email_key,
    )))
    .with_closure_participant(Arc::new(
        campaign_store.closure_participant(Arc::new(df_campaign::clock::SystemClock)),
    ));
    accounts
        .backfill_verified_email_keys()
        .await
        .map_err(|_| OpenError::AccountStore)?;
    Ok((accounts, campaign_store))
}

fn database_error(error: crate::database::DatabaseError) -> OpenError {
    let (number, cause) = match &error {
        crate::database::DatabaseError::Migration { number, cause } => (*number, Some(cause)),
        crate::database::DatabaseError::Query(cause) => (0, Some(cause)),
        crate::database::DatabaseError::Connect => (0, None),
    };
    let database = cause.and_then(|cause| cause.as_db_error());
    df_observe::record_audit_line(
        "hosted.database_failed",
        database_failed_line(
            number,
            database.map(|db| db.code().code()),
            database.map(|db| db.message()),
        ),
    );
    if number == 0 {
        OpenError::Database
    } else {
        OpenError::Migration(number)
    }
}

/// The startup line of a database failure: the migration and SQLSTATE, and for a finance
/// diagnostic a migration raises itself (SQLSTATE class `FN`, e.g. 0085's unattributed settlement
/// rows with the first operation id) its message too. Other server messages may quote row data and
/// are left out.
fn database_failed_line(number: i32, sqlstate: Option<&str>, message: Option<&str>) -> String {
    let mut line = format!(
        "HOSTED database_failed migration={number} sqlstate={}",
        sqlstate.unwrap_or("connection")
    );
    if let (Some(code), Some(message)) = (sqlstate, message)
        && code.starts_with("FN")
    {
        line.push_str(" detail=");
        line.push_str(message);
    }
    line
}

const READYZ_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct ReadinessProbe {
    pool: crate::database::Pool,
}

impl ReadinessProbe {
    async fn check(&self) -> bool {
        let Ok(conn) = self.pool.acquire().await else {
            return false;
        };
        conn.client.query_one("SELECT 1", &[]).await.is_ok()
    }
}

async fn readyz(
    State(probe): State<ReadinessProbe>,
) -> (StatusCode, axum::Json<serde_json::Value>) {
    let healthy = tokio::time::timeout(READYZ_TIMEOUT, probe.check())
        .await
        .unwrap_or(false);
    if healthy {
        (
            StatusCode::OK,
            axum::Json(serde_json::json!({ "status": "ready" })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({ "status": "not_ready" })),
        )
    }
}

pub(crate) fn apply_private_headers(response: &mut axum::response::Response) {
    let headers = response.headers_mut();
    headers
        .entry(axum::http::header::CACHE_CONTROL)
        .or_insert(axum::http::HeaderValue::from_static("no-store"));
    headers
        .entry(axum::http::header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(axum::http::HeaderValue::from_static("nosniff"));
    headers
        .entry(axum::http::header::REFERRER_POLICY)
        .or_insert(axum::http::HeaderValue::from_static("no-referrer"));
    headers
        .entry(axum::http::header::X_FRAME_OPTIONS)
        .or_insert(axum::http::HeaderValue::from_static("DENY"));
}

pub(crate) async fn private_headers(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    apply_private_headers(&mut response);
    response
}

/// Test fixtures' bundle directories hold a placeholder page; this adds a placeholder file for
/// each adventure picture the catalog publishes, so `Hosted::open` accepts the bundle.
#[cfg(test)]
pub(crate) fn write_adventure_pictures(bundle: &std::path::Path) {
    let directory = bundle.join(df_campaign::catalog::PUBLISHED_PICTURE_DIRECTORY);
    std::fs::create_dir_all(&directory).unwrap();
    let catalog = df_campaign::catalog::AdventureCatalog::parse(include_str!(
        "../../../content/adventures.json"
    ))
    .unwrap();
    for adventure in catalog.adventures() {
        std::fs::write(
            directory.join(adventure.picture_file()),
            df_campaign::catalog::PLACEHOLDER_WEBP,
        )
        .unwrap();
    }
}

#[cfg(test)]
mod database_failed_tests {
    use super::database_failed_line;

    #[test]
    fn hosted_runtime_connection_budget_fits_under_role_connection_limit_16() {
        let total = super::ACCOUNT_POOL_SIZE
            + (super::CAMPAIGN_STORE_POOL_SIZE * 2)
            + crate::database::SECONDARY_POOL_SIZE
            + crate::database::DEFAULT_POOL_SIZE
            + super::HOST_FUNDING_POOL_SIZE
            + super::OPERATOR_STORE_CONNECTIONS
            + super::SUPPORT_WORKER_CONNECTIONS;
        assert_eq!(total, 13);
        assert!(
            total <= super::MAX_RUNTIME_DB_CONNECTIONS,
            "Hosted::open() worst-case runtime connections ({total}) exceeds cap ({})",
            super::MAX_RUNTIME_DB_CONNECTIONS
        );
    }

    #[test]
    fn a_finance_diagnostic_keeps_its_message_and_others_keep_only_the_sqlstate() {
        assert_eq!(
            database_failed_line(
                85,
                Some("FN003"),
                Some("0085: 1 system resolution row(s) ... (first operation ab12)")
            ),
            "HOSTED database_failed migration=85 sqlstate=FN003 detail=0085: 1 system \
             resolution row(s) ... (first operation ab12)"
        );
        assert_eq!(
            database_failed_line(12, Some("23505"), Some("duplicate key value (email)=(a@b)")),
            "HOSTED database_failed migration=12 sqlstate=23505"
        );
        assert_eq!(
            database_failed_line(0, None, None),
            "HOSTED database_failed migration=0 sqlstate=connection"
        );
    }

    #[tokio::test]
    async fn private_headers_adds_security_headers_and_preserves_explicit_ones() {
        use axum::body::Body;
        use axum::http::{HeaderValue, Request, header};
        use tower::ServiceExt as _;

        let app = axum::Router::new()
            .route("/default", axum::routing::get(|| async { "ok" }))
            .route(
                "/custom",
                axum::routing::get(|| async {
                    let mut headers = axum::http::HeaderMap::new();
                    headers.insert(
                        header::X_FRAME_OPTIONS,
                        HeaderValue::from_static("SAMEORIGIN"),
                    );
                    headers.insert(
                        header::REFERRER_POLICY,
                        HeaderValue::from_static("strict-origin"),
                    );
                    (headers, "ok")
                }),
            )
            .layer(axum::middleware::from_fn(super::private_headers));

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/default")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.headers().get(header::X_CONTENT_TYPE_OPTIONS),
            Some(&HeaderValue::from_static("nosniff"))
        );
        assert_eq!(
            response.headers().get(header::REFERRER_POLICY),
            Some(&HeaderValue::from_static("no-referrer"))
        );
        assert_eq!(
            response.headers().get(header::X_FRAME_OPTIONS),
            Some(&HeaderValue::from_static("DENY"))
        );

        let custom = app
            .oneshot(
                Request::builder()
                    .uri("/custom")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            custom.headers().get(header::X_CONTENT_TYPE_OPTIONS),
            Some(&HeaderValue::from_static("nosniff"))
        );
        assert_eq!(
            custom.headers().get(header::X_FRAME_OPTIONS),
            Some(&HeaderValue::from_static("SAMEORIGIN"))
        );
        assert_eq!(
            custom.headers().get(header::REFERRER_POLICY),
            Some(&HeaderValue::from_static("strict-origin"))
        );
    }
}
