//! Native account API adapters; missing owner contracts refuse without changing state.

use std::{
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use df_account_app::{
    api::ProviderSwitch,
    wire::{
        AccountStats, ActionOutcome, BalanceView, ClosureBlocker, DisputeRow, FundingView,
        InstantRange, LedgerEntry, LedgerKind, LineStatus, OverviewView, PacePreset, ProviderRow,
        ReconciliationView, RefundableLot, StatementFilter, StatementsView, TrialView,
    },
};
use df_commerce::funding::TrialDecision;
use df_commerce::{finance_ids::PayerId, ledger::CurrencyTag};
use df_customer::AccountStore;
use df_finance::service::TrialOutcome;
use df_persistence::account_store::PostgresAccountStore;
use df_portal::app_api::ports::{
    AccountReviewSearch, AllocationReplay, FinancePort, FinanceSummary, FundingTarget, OperatorAct,
    PortError, PortResult,
};
use df_types::{AccountId, CampaignId, OperationId, SessionId};

#[path = "finance_service.rs"]
mod backend;
#[path = "finance_customer.rs"]
mod customer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
enum CustomerPace {
    Story,
    Immersive,
    Cinematic,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerPrice {
    name: CustomerPace,
    micro_dollars_per_hour: u64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerPrices {
    price_version_id: String,
    effective_date: String,
    /// Whether the owner has approved this price version. Until it is true the version is
    /// published as a proposed pilot and the portal offers no payment method (see
    /// `customer_prices_summary`).
    #[serde(default)]
    approved: bool,
    prices: [CustomerPrice; 3],
}

/// What the portal reads from the customer price file: the version, its effective date and its
/// approval.
pub(crate) struct CatalogSummary {
    pub(crate) price_version_id: String,
    pub(crate) effective_date: String,
    pub(crate) approved: bool,
}

/// Reads the customer price file at `path` (the caller's, from `Config::customer_prices`) and
/// returns its version, date and approval, or `PortError::Unavailable` when it is unreadable or
/// invalid.
pub(crate) fn customer_prices_summary(path: &std::path::Path) -> PortResult<CatalogSummary> {
    let bytes = std::fs::read(path).map_err(|_| PortError::Unavailable)?;
    let prices = CustomerPrices::parse(&bytes)?;
    Ok(CatalogSummary {
        price_version_id: prices.price_version_id,
        effective_date: prices.effective_date,
        approved: prices.approved,
    })
}

impl CustomerPrices {
    fn parse(bytes: &[u8]) -> PortResult<Self> {
        let prices: Self = serde_json::from_slice(bytes).map_err(|_| PortError::Unavailable)?;
        let date = prices.effective_date.as_bytes();
        if date.len() != 10
            || date.iter().enumerate().any(|(index, byte)| {
                if index == 4 || index == 7 {
                    *byte != b'-'
                } else {
                    !byte.is_ascii_digit()
                }
            })
        {
            return Err(PortError::Unavailable);
        }
        for name in [
            CustomerPace::Story,
            CustomerPace::Immersive,
            CustomerPace::Cinematic,
        ] {
            if prices
                .prices
                .iter()
                .filter(|price| price.name == name)
                .count()
                != 1
            {
                return Err(PortError::Unavailable);
            }
        }
        Ok(prices)
    }

    fn amount(&self, name: CustomerPace) -> PortResult<u64> {
        self.prices
            .iter()
            .find(|price| price.name == name)
            .map(|price| price.micro_dollars_per_hour)
            .ok_or(PortError::Unavailable)
    }
}

/// Where the customer price file is read from when no configuration says otherwise.
#[cfg(test)]
pub(crate) const DEFAULT_CUSTOMER_PRICES: &str = "content/customer-prices.json";

/// Publishes the customer price version in the file at `path` (found by configuration, beside the
/// portal config, never by a path written in the code that deploys it).
///
/// `path` is the caller's: this reads the file (on a blocking thread) and never chooses a location.
/// Callers pass `Config::customer_prices`: hosted startup (`runtime.rs`) and
/// `database::migrate_with_prices`. An unreadable file is `PortError::Unavailable`; a parse or
/// publish failure returns that step's port error.
pub(crate) async fn publish_customer_prices(
    client: &mut tokio_postgres::Client,
    path: &std::path::Path,
) -> PortResult<()> {
    let path = path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(path))
        .await
        .map_err(|_| PortError::Unavailable)?
        .map_err(|_| PortError::Unavailable)?;
    let config = CustomerPrices::parse(&bytes)?;
    let version_id = df_commerce::finance_ids::PriceVersionId::from_hex(&config.price_version_id)
        .ok_or(PortError::Unavailable)?;
    let effective: i64 = client
        .query_one(
            "SELECT (extract(epoch FROM ($1::text::date::timestamp AT TIME ZONE 'UTC')) \
             * 1000)::bigint",
            &[&config.effective_date],
        )
        .await
        .map_err(|_| PortError::Unavailable)?
        .try_get(0)
        .map_err(|_| PortError::Unavailable)?;
    let version = df_commerce::price_schedule::PriceVersion {
        id: version_id,
        label: format!("customer-{}", config.effective_date),
        currency: CurrencyTag::USD,
        platform_rate_micro_dollars_per_hour: 0,
        markup_numerator: 1,
        markup_denominator: 1,
        tariff: Vec::new(),
        proposed_pilot: !config.approved,
    };
    df_finance::host_funding::publish_host_price_version(
        client,
        &version,
        df_finance::host_funding::HostPrices {
            story_micro_dollars: config.amount(CustomerPace::Story)?,
            immersive_micro_dollars: config.amount(CustomerPace::Immersive)?,
            cinematic_micro_dollars: config.amount(CustomerPace::Cinematic)?,
        },
        effective,
    )
    .await
    .map_err(host_funding_error)?;
    df_observe::record_audit_line(
        "hosted.customer_prices_published",
        format!(
            "SPEND customer_prices_published version={} effective_date={}",
            config.price_version_id, config.effective_date,
        ),
    );
    Ok(())
}

/// Failed trial attempts after which the dashboard says the credit is delayed. The worker keeps
/// retrying, at a growing pause.
const TRIAL_DELAYED_AFTER: u32 = 5;
/// The pause after an account's first failed trial attempt; it doubles per failure.
const TRIAL_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(30);
/// The longest pause between attempts for one account.
const TRIAL_RETRY_LONGEST: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// One trial attempt, from the account read to the ledger commit, gives up after this long.
const TRIAL_ATTEMPT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Opening a replacement finance connection, settings included, gives up after this long.
const RECONNECT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
/// After a failed opening, callers are refused at once for this long.
const RECONNECT_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);

/// Accounts one worker pass attempts; the next pass continues after the last one, so a long
/// outage is worked through in fixed-size steps.
const TRIAL_BATCH: u32 = 50;

/// Why a trial attempt did not finish: the closed vocabulary of `hosted.trial_worker_failed`.
#[derive(Clone, Copy)]
enum TrialFailure {
    Port(PortError),
    /// The attempt, including its wait for the finance connection, ran out of time.
    Deadline,
    /// The account store refused the claim and the account is not barred (it may be closing, or
    /// its address changed): the request stays and is tried again after a pause.
    AccountRefused,
}

impl TrialFailure {
    /// The audit value (`telemetry.rs` `TRIAL_ERRORS`).
    fn label(self) -> &'static str {
        match self {
            Self::Port(PortError::Unavailable) => "unavailable",
            Self::Port(PortError::UnknownOutcome) => "unknown_outcome",
            Self::Port(PortError::Forbidden) => "forbidden",
            Self::Port(PortError::NotFound) => "not_found",
            Self::Port(_) => "other",
            Self::Deadline => "deadline",
            Self::AccountRefused => "account_refused",
        }
    }
}

pub(crate) use df_finance::settlement::{DisputeFact, DisputeStage, RefundFact};

/// The refunds and disputes a receipt recorded, as the ledger settles them.
#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) disputes: Vec<DisputeFact>,
    pub(crate) refunds: Vec<RefundFact>,
}

/// What the ledger holds for a purchase after settling.
pub(crate) struct Ledger {
    /// Whether any lot was posted for the purchase.
    pub(crate) found: bool,
    /// What can still be spent or held, in micro-dollars, after refunds and lost disputes.
    pub(crate) remaining_micro_dollars: u64,
}

/// The running trial worker; dropping it stops the worker.
pub(crate) struct TrialWorker(tokio::task::JoinHandle<()>);

impl Drop for TrialWorker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Opens a fresh finance database connection.
pub(crate) type Reconnect = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<
                            crate::database::Connection,
                            crate::database::DatabaseError,
                        >,
                    > + Send,
            >,
        > + Send
        + Sync,
>;

#[derive(Clone)]
pub(crate) struct Finance {
    inner: Arc<Inner>,
}

struct FinanceSlot {
    service: Option<backend::Service>,
    /// The reader task of the finance connection; replaced with it when it is rebuilt.
    driver: Option<crate::database::Driver>,
}

struct FinanceGuard<'a>(tokio::sync::MutexGuard<'a, FinanceSlot>);

impl Deref for FinanceGuard<'_> {
    type Target = backend::Service;

    fn deref(&self) -> &Self::Target {
        self.0
            .service
            .as_ref()
            .expect("finance guard always holds a service")
    }
}

impl DerefMut for FinanceGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .service
            .as_mut()
            .expect("finance guard always holds a service")
    }
}

struct Inner {
    slots: Vec<tokio::sync::Mutex<FinanceSlot>>,
    slot_open: Vec<AtomicBool>,
    next: AtomicUsize,
    /// Opens a new finance connection when a slot is empty or its connection has closed.
    reconnect: Option<Reconnect>,
    /// Held while a replacement connection is being opened: one opener at a time.
    reconnecting: tokio::sync::Mutex<()>,
    /// When the last attempt to open a replacement failed.
    reconnect_failed_at: std::sync::Mutex<Option<std::time::Instant>>,
    accounts: PostgresAccountStore,
    /// The campaign owner, for the campaign names and table paces the credit pages show. Set once
    /// at composition ([`Finance::connect_campaigns`]).
    campaigns: std::sync::OnceLock<std::sync::Weak<crate::campaigns::Campaigns>>,
    /// Where the next worker pass continues (the last account of a full batch).
    trial_cursor: std::sync::Mutex<Option<AccountId>>,
}

/// Authoritative sum of unclosed (`replayable`) checkout receipts across every known processor
/// (`hosted.stripe_checkout`, `hosted.paypal_checkout`, `hosted.development_receipt`) for account
/// `$1` (`bytea`, 16 bytes), in micro-dollars.
const PENDING_CHECKOUTS_MICRO_USD_SQL: &str = "\
    SELECT (coalesce(sum(amount_cents), 0)::bigint * 10000)::bigint FROM (\
        SELECT amount_cents::bigint AS amount_cents FROM hosted.stripe_checkout \
         WHERE account_id = $1 AND replayable \
        UNION ALL \
        SELECT amount_cents::bigint AS amount_cents FROM hosted.paypal_checkout \
         WHERE account_id = $1 AND replayable \
        UNION ALL \
        SELECT amount_cents::bigint AS amount_cents FROM hosted.development_receipt \
         WHERE account_id = $1 AND replayable\
    ) p";

impl Finance {
    /// The ledger adapter over one finance connection and the account store. Without
    /// [`Self::with_reconnect`] or [`Self::with_pool`] a closed connection stays closed and every
    /// ledger call fails `Unavailable`. The trial key comes from the account store
    /// (`with_email_grant_key`).
    pub(crate) fn new(
        connection: crate::database::Connection,
        accounts: PostgresAccountStore,
    ) -> PortResult<Self> {
        Ok(Self {
            inner: Arc::new(Inner {
                slots: vec![tokio::sync::Mutex::new(FinanceSlot {
                    service: Some(backend::create(connection.client)?),
                    driver: Some(connection.driver),
                })],
                slot_open: vec![AtomicBool::new(true)],
                next: AtomicUsize::new(0),
                reconnect: None,
                reconnecting: tokio::sync::Mutex::new(()),
                reconnect_failed_at: std::sync::Mutex::new(None),
                accounts,
                campaigns: std::sync::OnceLock::new(),
                trial_cursor: std::sync::Mutex::default(),
            }),
        })
    }

    /// Gives the adapter the campaign owner it reads campaign names and table paces from, and
    /// changes paces through. Called once at composition; a second call changes nothing.
    pub(crate) fn connect_campaigns(&self, campaigns: &Arc<crate::campaigns::Campaigns>) {
        let _ = self.inner.campaigns.set(Arc::downgrade(campaigns));
    }

    /// Lets the adapter open a new finance connection when the current one has closed (see
    /// [`Self::ensure_connected`]). Call it before the adapter is cloned.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn with_reconnect(mut self, reconnect: Reconnect) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.reconnect = Some(reconnect);
        }
        self
    }

    /// Configures a bounded pool of `size` finance connections that open lazily and reconnect via
    /// `reconnect` when closed. Call it before the adapter is cloned.
    pub(crate) fn with_pool(mut self, size: usize, reconnect: Reconnect) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            let target = size.max(1);
            while inner.slots.len() < target {
                inner.slots.push(tokio::sync::Mutex::new(FinanceSlot {
                    service: None,
                    driver: None,
                }));
                inner.slot_open.push(AtomicBool::new(false));
            }
            inner.reconnect = Some(reconnect);
        }
        self
    }

    async fn dial_slot(&self, slot_index: usize, replacing_closed: bool) -> PortResult<()> {
        let Some(reconnect) = &self.inner.reconnect else {
            return Err(PortError::Unavailable);
        };
        let _only_opener = self.inner.reconnecting.lock().await;
        {
            let guard = self.inner.slots[slot_index].lock().await;
            if guard
                .service
                .as_ref()
                .is_some_and(|svc| !svc.client().is_closed())
            {
                self.inner.slot_open[slot_index].store(true, Ordering::Release);
                return Ok(());
            }
        }
        if self
            .inner
            .reconnect_failed_at
            .lock()
            .is_ok_and(|failed| failed.is_some_and(|at| at.elapsed() < RECONNECT_COOLDOWN))
        {
            return Err(PortError::Unavailable);
        }
        let opened = tokio::time::timeout(RECONNECT_DEADLINE, reconnect()).await;
        let Ok(Ok(connection)) = opened else {
            if let Ok(mut failed) = self.inner.reconnect_failed_at.lock() {
                *failed = Some(std::time::Instant::now());
            }
            return Err(PortError::Unavailable);
        };
        let service = backend::create(connection.client)?;
        let mut guard = self.inner.slots[slot_index].lock().await;
        guard.service = Some(service);
        guard.driver = Some(connection.driver);
        self.inner.slot_open[slot_index].store(true, Ordering::Release);
        if replacing_closed {
            df_observe::record_audit_line(
                "hosted.finance_reconnected",
                "HOSTED finance_reconnected".to_owned(),
            );
        }
        Ok(())
    }

    fn first_open_slot_from(&self, start: usize) -> Option<usize> {
        let len = self.inner.slots.len();
        (0..len)
            .map(|offset| (start + offset) % len)
            .find(|&idx| self.inner.slot_open[idx].load(Ordering::Acquire))
    }

    async fn wait_for_open_slot(
        &self,
        start: usize,
        failed_index: usize,
    ) -> Option<FinanceGuard<'_>> {
        let len = self.inner.slots.len();
        // First check if any open slot became idle while the dial was in flight.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.inner.slots[idx].try_lock()
                && guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
            {
                self.inner.slot_open[idx].store(true, Ordering::Release);
                return Some(FinanceGuard(guard));
            }
        }
        // Otherwise wait on another slot known to hold an open connection.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if idx == failed_index || !self.inner.slot_open[idx].load(Ordering::Acquire) {
                continue;
            }
            let guard = self.inner.slots[idx].lock().await;
            if guard
                .service
                .as_ref()
                .is_some_and(|svc| !svc.client().is_closed())
            {
                return Some(FinanceGuard(guard));
            }
            self.inner.slot_open[idx].store(false, Ordering::Release);
        }
        None
    }

    /// Checks out a connected finance service slot from the bounded pool, preferring already-open
    /// idle slots, dialing lazily without holding any slot mutex during connect, and falling back
    /// to waiting on an already-open slot if dialing an additional slot fails.
    async fn acquire(&self) -> PortResult<FinanceGuard<'_>> {
        let len = self.inner.slots.len();
        let start = self.inner.next.fetch_add(1, Ordering::Relaxed) % len;
        // Pass 1: prefer an already-open, non-closed idle slot before dialing an un-opened slot.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.inner.slots[idx].try_lock() {
                if guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
                {
                    self.inner.slot_open[idx].store(true, Ordering::Release);
                    return Ok(FinanceGuard(guard));
                }
                self.inner.slot_open[idx].store(false, Ordering::Release);
            }
        }
        // Pass 2: claim any unlocked slot to dial/reconnect, or await an already-open slot.
        let (slot_index, guard) = {
            let mut chosen = None;
            for offset in 0..len {
                let idx = (start + offset) % len;
                if let Ok(guard) = self.inner.slots[idx].try_lock() {
                    chosen = Some((idx, guard));
                    break;
                }
            }
            match chosen {
                Some(found) => found,
                None => {
                    let wait_idx = self.first_open_slot_from(start).unwrap_or(start);
                    (wait_idx, self.inner.slots[wait_idx].lock().await)
                }
            }
        };
        let (needs_dial, replacing_closed) = match &guard.service {
            Some(svc) if !svc.client().is_closed() => (false, false),
            Some(_) => (true, true),
            None => (true, false),
        };
        if !needs_dial {
            self.inner.slot_open[slot_index].store(true, Ordering::Release);
            return Ok(FinanceGuard(guard));
        }
        self.inner.slot_open[slot_index].store(false, Ordering::Release);
        drop(guard);
        if let Err(err) = self.dial_slot(slot_index, replacing_closed).await {
            if let Some(fallback) = self.wait_for_open_slot(start, slot_index).await {
                return Ok(fallback);
            }
            return Err(err);
        }
        let guard = self.inner.slots[slot_index].lock().await;
        if guard
            .service
            .as_ref()
            .is_none_or(|svc| svc.client().is_closed())
        {
            self.inner.slot_open[slot_index].store(false, Ordering::Release);
            drop(guard);
            if let Some(fallback) = self.wait_for_open_slot(start, slot_index).await {
                return Ok(fallback);
            }
            return Err(PortError::Unavailable);
        }
        self.inner.slot_open[slot_index].store(true, Ordering::Release);
        Ok(FinanceGuard(guard))
    }

    /// Ensures at least one pooled finance connection is open, repairing a closed connection
    /// within [`RECONNECT_DEADLINE`] and respecting [`RECONNECT_COOLDOWN`].
    async fn ensure_connected(&self) -> PortResult<()> {
        for slot in &self.inner.slots {
            if let Ok(guard) = slot.try_lock()
                && guard
                    .service
                    .as_ref()
                    .is_some_and(|svc| !svc.client().is_closed())
            {
                return Ok(());
            }
        }
        let _guard = self.acquire().await?;
        Ok(())
    }

    pub(crate) async fn purchase(
        &self,
        account: AccountId,
        cents: u32,
        reference: &str,
    ) -> PortResult<()> {
        self.purchase_from(
            account,
            cents,
            "development",
            None,
            reference,
            &Facts::default(),
        )
        .await
        .map(|_| ())
    }

    /// Posts a confirmed Stripe payment. A test-mode receipt posts under the processor key
    /// `stripe_test`, never `stripe`, so test money cannot mix with the live ledger.
    pub(crate) async fn stripe_purchase(
        &self,
        account: AccountId,
        cents: u32,
        reference: &str,
        is_test_mode: bool,
        facts: &Facts,
    ) -> PortResult<Ledger> {
        let (processor, legacy) = if is_test_mode {
            ("stripe_test", Some("stripe"))
        } else {
            ("stripe", None)
        };
        self.purchase_from(account, cents, processor, legacy, reference, facts)
            .await
    }

    /// Posts a confirmed PayPal capture. A sandbox receipt posts under the processor key
    /// `paypal_sandbox`, never `paypal`, so sandbox money cannot mix with the live ledger.
    pub(crate) async fn paypal_purchase(
        &self,
        account: AccountId,
        cents: u32,
        reference: &str,
        is_test_mode: bool,
        facts: &Facts,
    ) -> PortResult<Ledger> {
        let (processor, legacy) = if is_test_mode {
            ("paypal_sandbox", Some("paypal"))
        } else {
            ("paypal", None)
        };
        self.purchase_from(account, cents, processor, legacy, reference, facts)
            .await
    }

    /// Posts straight to the ledger under `processor`, skipping this service's own preflight, and
    /// returns the SQLSTATE the database refused it with, if it did.
    #[cfg(test)]
    pub(crate) async fn post_unchecked_for_test(
        &self,
        account: AccountId,
        processor: &str,
        reference: &str,
    ) -> Option<String> {
        self.acquire()
            .await
            .ok()?
            .apply_purchase(df_finance::service::PurchaseCommand {
                payer: PayerId::from_array(*account.as_bytes()),
                processor,
                payment_ref: reference,
                currency: CurrencyTag::USD,
                amount_micro_dollars: 20_000_000,
            })
            .await
            .err()
            .map(|error| error.sqlstate().unwrap_or("none").to_owned())
    }

    /// Opens a ledger dispute under `dispute_ref` on the lot of `payment_ref`, as an earlier build
    /// held a processor dispute, so an upgrade can be tested against it.
    #[cfg(test)]
    pub(crate) async fn open_dispute_for_test(
        &self,
        processor: &str,
        payment_ref: &str,
        dispute_ref: &str,
        micro_dollars: u64,
    ) {
        let mut service = self.acquire().await.unwrap();
        let lot: Vec<u8> = service
            .client()
            .query_one(
                "SELECT lot_id FROM finance.funding_lot WHERE processor=$1 AND payment_ref=$2",
                &[&processor, &payment_ref],
            )
            .await
            .unwrap()
            .get(0);
        let lot = df_commerce::finance_ids::LotId::from_array(lot.try_into().unwrap());
        service
            .open_dispute(lot, processor, dispute_ref, micro_dollars, 0)
            .await
            .unwrap();
    }

    /// Closes the dispute `open_dispute_for_test` opened as lost for `micro_dollars`.
    #[cfg(test)]
    pub(crate) async fn lose_dispute_for_test(
        &self,
        processor: &str,
        payment_ref: &str,
        dispute_ref: &str,
        micro_dollars: u64,
    ) {
        let mut service = self.acquire().await.unwrap();
        let lot: Vec<u8> = service
            .client()
            .query_one(
                "SELECT lot_id FROM finance.funding_lot WHERE processor=$1 AND payment_ref=$2",
                &[&processor, &payment_ref],
            )
            .await
            .unwrap()
            .get(0);
        let lot = df_commerce::finance_ids::LotId::from_array(lot.try_into().unwrap());
        service
            .close_dispute(
                lot,
                processor,
                dispute_ref,
                df_commerce::dispute::DisputeOutcome::Lost {
                    disputed_micro_dollars: micro_dollars,
                },
            )
            .await
            .unwrap();
    }

    /// Reconciles the ledger to the facts a receipt recorded, in one transaction, and says what
    /// remains of the purchase. See `df_finance::settlement`: the result depends only on the set
    /// of facts, never on the order they arrived in, and a replay changes nothing.
    pub(crate) async fn settle_purchase(
        &self,
        processors: &[&str],
        reference: &str,
        facts: &Facts,
    ) -> PortResult<Ledger> {
        self.settle(None, processors, reference, facts).await
    }

    async fn settle(
        &self,
        purchase: Option<df_finance::service::PurchaseCommand<'_>>,
        processors: &[&str],
        reference: &str,
        facts: &Facts,
    ) -> PortResult<Ledger> {
        let settled = self
            .acquire()
            .await?
            .settle_payment_with_reserved_query(
                purchase,
                &df_finance::settlement::PaymentFacts {
                    processors,
                    payment_ref: reference,
                    disputes: &facts.disputes,
                    refunds: &facts.refunds,
                },
                Some(PENDING_CHECKOUTS_MICRO_USD_SQL),
            )
            .await
            .map_err(finance_error)?;
        Ok(Ledger {
            found: settled.found,
            remaining_micro_dollars: settled.remaining_micro_dollars,
        })
    }

    /// Grants the account its trial in one ledger transaction (`grant_trial_decision`): the
    /// database admits the account in that same transaction, so the account's claim and the
    /// ledger rows commit or roll back together. The finance connection is held only for that
    /// transaction, never across the account reads or writes around it. The address key is first
    /// made current (a release that verified or changed the address without recording the key is
    /// repaired here; if one changes it again before the claim, the claim refuses and the request
    /// stays). A refusal because the address's key already received a trial bars the account for
    /// good. A claim refused for any other reason leaves the request in place: it may be closing,
    /// or have moved to another address, and a later attempt decides.
    async fn grant_trial(&self, account: AccountId) -> Result<(), TrialFailure> {
        let unavailable = |_| TrialFailure::Port(PortError::Unavailable);
        let Some(key) = self
            .inner
            .accounts
            .ensure_verified_email_key(account)
            .await
            .map_err(unavailable)?
        else {
            return Ok(());
        };
        let outcome = {
            let mut service = self.acquire().await.map_err(TrialFailure::Port)?;
            service
                .grant_trial_decision_with_reserved_query(
                    PayerId::from_array(*account.as_bytes()),
                    key,
                    CurrencyTag::USD,
                    Some(PENDING_CHECKOUTS_MICRO_USD_SQL),
                )
                .await
                .map_err(|error| TrialFailure::Port(finance_error(error)))?
        };
        df_observe::record_audit_line(
            "hosted.trial_decision",
            format!(
                "SPEND trial_decision account={} outcome={}",
                df_commerce::finance_ids::hex(account.as_bytes()),
                trial_outcome_label(&outcome)
            ),
        );
        let accounts = &self.inner.accounts;
        match outcome {
            // The claim recorded the grant and cleared the request in the posting transaction.
            TrialOutcome::Granted(_) => Ok(()),
            TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToEmail) => {
                accounts.bar_trial(account).await.map_err(unavailable)
            }
            // The ledger already holds this account's grant: record it on the account.
            TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToAccount) => accounts
                .settle_trial_from_ledger(account)
                .await
                .map_err(unavailable)?
                .then_some(())
                .ok_or(TrialFailure::Port(PortError::Unavailable)),
            TrialOutcome::LedgerRefused(_) => accounts
                .finish_trial_due(account, &key)
                .await
                .map_err(unavailable),
            TrialOutcome::AccountRefused => {
                accounts
                    .bar_trial_if_address_key_taken(account)
                    .await
                    .map_err(unavailable)?;
                if accounts
                    .is_trial_barred(account)
                    .await
                    .map_err(unavailable)?
                {
                    Ok(())
                } else {
                    Err(TrialFailure::AccountRefused)
                }
            }
        }
    }

    /// One bounded trial attempt for `account`. A failure is counted, paused and audited; the
    /// caller decides whether it matters.
    async fn attempt_trial(&self, account: AccountId) -> Result<(), TrialFailure> {
        let accounts = &self.inner.accounts;
        // The failures the attempt begins with: its result applies only while they still stand.
        let seen = accounts
            .trial_standing(account)
            .await
            .map_or(0, |standing| standing.failures);
        let result = tokio::time::timeout(TRIAL_ATTEMPT_DEADLINE, self.grant_trial(account))
            .await
            .unwrap_or(Err(TrialFailure::Deadline));
        match result {
            Ok(()) => {
                let _ = accounts.clear_trial_failures(account, seen).await;
            }
            Err(failure) => {
                // The count and the pause are recorded on the account, so they outlast this
                // process and every replica agrees on them.
                let count = accounts
                    .record_trial_failure(
                        account,
                        seen,
                        df_customer::Clock::now_ms(&df_customer::SystemClock),
                        u64::try_from(TRIAL_RETRY_FIRST.as_millis()).unwrap_or(u64::MAX),
                        u64::try_from(TRIAL_RETRY_LONGEST.as_millis()).unwrap_or(u64::MAX),
                    )
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(seen.saturating_add(1));
                df_observe::record_audit_line(
                    "hosted.trial_worker_failed",
                    format!(
                        "HOSTED trial_worker_failed account={} attempt={count} error={}",
                        df_commerce::finance_ids::hex(account.as_bytes()),
                        failure.label()
                    ),
                );
            }
        }
        result
    }

    /// The durable step after verification: grants the trial to the accounts the account store
    /// marked due, [`TRIAL_BATCH`] at a time, each pass continuing where the last stopped. One
    /// account's failure is counted and paused, never aborting the others, and never ending its
    /// retries (the pause grows to [`TRIAL_RETRY_LONGEST`]). Returns how many accounts got an
    /// answer.
    pub(crate) async fn grant_due_trials(&self) -> PortResult<usize> {
        let unavailable = |_| PortError::Unavailable;
        self.ensure_connected().await?;
        let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
        let after = self
            .inner
            .trial_cursor
            .lock()
            .map_or(None, |cursor| *cursor);
        let mut due = self
            .inner
            .accounts
            .accounts_due_for_trial(TRIAL_BATCH, after, now_ms)
            .await
            .map_err(unavailable)?;
        if due.is_empty() && after.is_some() {
            due = self
                .inner
                .accounts
                .accounts_due_for_trial(TRIAL_BATCH, None, now_ms)
                .await
                .map_err(unavailable)?;
        }
        if let Ok(mut cursor) = self.inner.trial_cursor.lock() {
            *cursor = (due.len() == TRIAL_BATCH as usize)
                .then(|| due.last().copied())
                .flatten();
        }
        let mut handled = 0;
        for account in due {
            if self.attempt_trial(account).await.is_ok() {
                handled += 1;
            }
        }
        Ok(handled)
    }

    /// Runs [`Self::grant_due_trials`] every `interval` until the handle is dropped.
    pub(crate) fn spawn_trial_worker(&self, interval: std::time::Duration) -> TrialWorker {
        let finance = self.clone();
        TrialWorker(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                if let Err(error) = finance.grant_due_trials().await {
                    df_observe::record_audit_line(
                        "hosted.trial_worker_failed",
                        format!(
                            "HOSTED trial_worker_failed pass error={}",
                            TrialFailure::Port(error).label()
                        ),
                    );
                }
            }
        }))
    }

    async fn purchase_from(
        &self,
        account: AccountId,
        cents: u32,
        processor: &str,
        legacy_processor: Option<&str>,
        reference: &str,
        facts: &Facts,
    ) -> PortResult<Ledger> {
        let processors: Vec<&str> = std::iter::once(processor).chain(legacy_processor).collect();
        // A payment an older build already posted under the pre-mode key must not post again: the
        // ledger deduplicates on processor plus reference, so the old key is checked explicitly.
        // Its reversals are still settled.
        if let Some(legacy) = legacy_processor {
            let posted = self
                .acquire()
                .await?
                .client()
                .query_opt(
                    "SELECT 1 FROM finance.funding_lot WHERE processor = $1 AND payment_ref = $2",
                    &[&legacy, &reference],
                )
                .await
                .map_err(|_| PortError::Unavailable)?;
            if posted.is_some() {
                df_observe::record_audit_line(
                    "hosted.purchase_posted",
                    format!(
                        "SPEND purchase_replayed_legacy_key processor={legacy} \
                         operation={reference}"
                    ),
                );
                return self.settle(None, &processors, reference, facts).await;
            }
        }
        let record = self
            .inner
            .accounts
            .account(account)
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?;
        if !record.is_verified {
            return Err(PortError::Forbidden);
        }
        // A production ledger never takes test-mode, sandbox or development money, whatever
        // profile the posting process runs as. The database enforces it in the posting's own
        // transaction (`hosted.refuse_test_money` on `finance.funding_lot`), so no process, older
        // binary or direct posting goes around it; this read only names the refusal.
        if is_test_processor(processor) {
            let production = self
                .acquire()
                .await?
                .client()
                .query_opt("SELECT is_production FROM hosted.ledger_environment", &[])
                .await
                .map_err(|_| PortError::Unavailable)?
                .is_some_and(|row| row.try_get::<_, bool>(0).unwrap_or(true));
            if production {
                df_observe::record_audit_line(
                    "hosted.test_credit_refused",
                    format!("SPEND test_credit_refused processor={processor}"),
                );
                return Err(PortError::Forbidden);
            }
        }
        let amount_micro_dollars = u64::from(cents) * 10_000;
        let already_applied = self
            .acquire()
            .await?
            .client()
            .query_opt(
                "SELECT 1 FROM finance.funding_lot WHERE processor = $1 AND payment_ref = $2",
                &[&processor, &reference],
            )
            .await
            .map_err(|_| PortError::Unavailable)?
            .is_some();
        // The posting and every restriction the facts already carry commit together, so the credit
        // is never spendable before they apply, not even for an instant or across a crash.
        let ledger = self
            .settle(
                Some(df_finance::service::PurchaseCommand {
                    payer: PayerId::from_array(*account.as_bytes()),
                    processor,
                    payment_ref: reference,
                    currency: CurrencyTag::USD,
                    amount_micro_dollars,
                }),
                &processors,
                reference,
                facts,
            )
            .await?;
        let outcome = if already_applied {
            "purchase_replayed"
        } else {
            "purchase"
        };
        df_observe::record_audit_line(
            "hosted.purchase_posted",
            format!(
                "SPEND {outcome} account={} processor={processor} operation={reference} \
                 amount_micro_dollars={amount_micro_dollars}",
                df_commerce::finance_ids::hex(account.as_bytes()),
            ),
        );
        Ok(ledger)
    }
}

/// Whether a ledger processor key names test, sandbox or development money: `development`, or any
/// key ending `_test` or `_sandbox` (the database trigger uses the same rule).
fn is_test_processor(processor: &str) -> bool {
    processor == "development" || processor.ends_with("_test") || processor.ends_with("_sandbox")
}

/// The closed audit vocabulary of a trial decision (`telemetry.rs` `TRIAL_OUTCOMES`).
fn trial_outcome_label(outcome: &TrialOutcome) -> &'static str {
    match outcome {
        TrialOutcome::Granted(_) => "granted",
        TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToAccount) => {
            "ledger_refused_account"
        }
        TrialOutcome::LedgerRefused(TrialDecision::AlreadyGrantedToEmail) => "ledger_refused_email",
        TrialOutcome::LedgerRefused(_) => "ledger_refused_other",
        TrialOutcome::AccountRefused => "account_refused",
    }
}

fn finance_error(error: df_finance::service::FinanceError) -> PortError {
    use df_commerce::dispute::DisputeRefusal;
    use df_commerce::funding_flows::FundingRefusal;
    use df_commerce::settlement::SettleRefusal;
    match error {
        df_finance::service::FinanceError::Funding(
            FundingRefusal::BalanceCapExceeded | FundingRefusal::SessionPoolCapExceeded,
        )
        | df_finance::service::FinanceError::Dispute(DisputeRefusal::BalanceCapExceeded)
        | df_finance::service::FinanceError::Settle(SettleRefusal::BalanceCapExceeded) => {
            df_observe::record_audit_line(
                "hosted.finance_balance_cap_exceeded",
                "SPEND finance_balance_cap_exceeded".to_owned(),
            );
            PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)
        }
        df_finance::service::FinanceError::Funding(_) => {
            df_observe::record_audit_line(
                "hosted.finance_unavailable",
                "HOSTED finance_unavailable".to_owned(),
            );
            PortError::Forbidden
        }
        _ => {
            df_observe::record_audit_line(
                "hosted.finance_unavailable",
                "HOSTED finance_unavailable".to_owned(),
            );
            PortError::UnknownOutcome
        }
    }
}

/// The port error of ending an unstarted lobby. A started table is `TableRunning`, a lobby that
/// ended without this cancellation is `TableAlreadyOpen` (the offer is stale), and not being the
/// host is `Forbidden`.
fn cancel_lobby_error(error: df_finance::host_funding::Error) -> PortError {
    use df_account_app::wire::Refusal;
    match error {
        df_finance::host_funding::Error::NotHost => PortError::Forbidden,
        df_finance::host_funding::Error::NotInLobby => PortError::Refused(Refusal::TableRunning),
        df_finance::host_funding::Error::Closed => PortError::Refused(Refusal::TableAlreadyOpen),
        other => host_funding_error(other),
    }
}

fn host_funding_error(error: df_finance::host_funding::Error) -> PortError {
    use df_finance::host_funding::Error;
    let (reason, refusal) = match error {
        Error::Finance(error) => return finance_error(error),
        Error::NotHost => ("not_host", PortError::NotFound),
        Error::RestrictedAccount => ("restricted_account", PortError::Forbidden),
        Error::PriceUnavailable => ("price_unavailable", PortError::Unavailable),
        Error::StalePriceVersion => (
            "stale_price",
            PortError::Because(
                df_account_app::wire::ErrorCode::StaleForm,
                df_account_app::wire_campaign::Reason::StaleRevision,
            ),
        ),
        Error::InvalidConsent | Error::ConsentRequired => (
            "consent_required",
            PortError::Refused(df_account_app::wire::Refusal::ConsentRequired),
        ),
        Error::InsufficientCredit => (
            "insufficient_credit",
            PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange),
        ),
        Error::NotInLobby | Error::Closed => ("session_closed", PortError::Forbidden),
    };
    df_observe::record_audit_line(
        "hosted.host_funding_refused",
        format!("SPEND host_funding_refused reason={reason}"),
    );
    refusal
}

impl FinancePort for Finance {
    async fn cancel_host_lobby(&self, account: AccountId, session: SessionId) -> PortResult<()> {
        let mut service = self.acquire().await?;
        // One transaction ends the session and releases its credit, so no failure strands credit.
        service
            .cancel_host_lobby(
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                PayerId::from_array(*account.as_bytes()),
            )
            .await
            .map_err(cancel_lobby_error)?;
        df_observe::record_audit_line(
            "hosted.session_cancelled_before_start",
            format!(
                "SESSION cancelled_before_start session={}",
                df_commerce::finance_ids::hex(session.as_bytes())
            ),
        );
        Ok(())
    }

    async fn host_credit(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> PortResult<Option<df_account_app::wire_campaign::HostCreditView>> {
        let service = self.acquire().await?;
        match service
            .host_quote(
                df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                PayerId::from_array(*account.as_bytes()),
            )
            .await
        {
            Ok(quote) => Ok(Some(df_account_app::wire_campaign::HostCreditView {
                price_version: *quote.price_version.as_bytes(),
                hourly_micro_dollars: quote.hourly_micro_dollars,
                available_micro_dollars: quote.available_micro_dollars,
                cap_micro_dollars: quote.cap_micro_dollars,
                terms_version: df_finance::host_funding::CONSENT_TERMS_VERSION,
                consented_at_ms: quote.consented_at_ms,
                is_fundable: quote.is_fundable,
            })),
            Err(df_finance::host_funding::Error::NotHost) => Ok(None),
            Err(df_finance::host_funding::Error::PriceUnavailable) => {
                df_observe::record_audit_line(
                    "hosted.host_price_unavailable",
                    format!(
                        "SPEND host_price_unavailable session={}",
                        df_commerce::finance_ids::hex(session.as_bytes())
                    ),
                );
                Ok(None)
            }
            Err(error) => Err(host_funding_error(error)),
        }
    }

    async fn consent_host_credit(
        &self,
        account: AccountId,
        session: SessionId,
        request: df_account_app::wire_campaign::HostConsentRequest,
        operation: OperationId,
    ) -> PortResult<()> {
        self.acquire()
            .await?
            .record_host_consent(df_finance::host_funding::ConsentCommand {
                session: df_commerce::finance_ids::SessionKey::from_array(*session.as_bytes()),
                account: PayerId::from_array(*account.as_bytes()),
                operation: df_commerce::finance_ids::OperationKey::from_array(
                    *operation.as_bytes(),
                ),
                price_version: df_commerce::finance_ids::PriceVersionId::from_array(
                    request.price_version,
                ),
                hourly_micro_dollars: request.hourly_micro_dollars,
                cap_micro_dollars: request.cap_micro_dollars,
                terms_version: request.terms_version,
            })
            .await
            .map_err(host_funding_error)
    }

    async fn overview(&self, account: AccountId, is_verified: bool) -> PortResult<OverviewView> {
        let record = self
            .inner
            .accounts
            .account(account)
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?;
        // Showing the balance never depends on the trial: an attempt that fails or times out is
        // recorded on the account and retried later by the worker, and the credit shows as
        // pending or delayed. The connection is repaired first, so a lost one is not counted as
        // the account's failure, and an attempt takes it only for its own ledger transaction.
        let now_ms = df_customer::Clock::now_ms(&df_customer::SystemClock);
        let standing = self.inner.accounts.trial_standing(account).await.ok();
        let connected = self.ensure_connected().await;
        if is_verified
            && record.is_verified
            && connected.is_ok()
            && standing.is_some_and(|standing| {
                !standing.is_settled && standing.retry_after_ms.is_none_or(|after| after <= now_ms)
            })
        {
            let _ = self.attempt_trial(account).await;
        }
        connected?;
        // Read again after the attempt; a failed read shows the credit as delayed, whichever
        // read it was.
        let standing = self.inner.accounts.trial_standing(account).await.ok();
        // One typed read, so the balance and the trial lot come from one snapshot.
        let overview = {
            let service = self.acquire().await?;
            service
                .account_overview(PayerId::from_array(*account.as_bytes()))
                .await
                .map_err(|_| PortError::Unavailable)?
        };
        let trial = match overview.trial_lot {
            Some(lot) if lot.remaining_micro_dollars == 0 => TrialView::Spent {
                granted_micro_dollars: lot.granted_micro_dollars,
            },
            Some(lot) => TrialView::Active {
                granted_micro_dollars: lot.granted_micro_dollars,
                remaining_micro_dollars: lot.remaining_micro_dollars,
            },
            None if !record.is_verified => TrialView::AwaitingVerification {
                amount_micro_dollars: df_commerce::funding::TrialPolicy::default()
                    .amount_micro_dollars,
            },
            None => match standing {
                Some(standing) if standing.is_barred => TrialView::NotEligible,
                Some(standing) if standing.failures >= TRIAL_DELAYED_AFTER => TrialView::Delayed,
                Some(standing) if standing.failures > 0 || standing.is_due => TrialView::Pending,
                _ => TrialView::Delayed,
            },
        };
        Ok(OverviewView {
            balance: BalanceView {
                purchased_available_micro_dollars: overview.purchased_available_micro_dollars,
                promotional_available_micro_dollars: overview.promotional_available_micro_dollars,
                allocated_micro_dollars: overview.allocated_micro_dollars,
                reserved_micro_dollars: overview.reserved_micro_dollars,
                consumed_this_month_micro_dollars: overview.consumed_this_month_micro_dollars,
            },
            trial,
        })
    }

    async fn funding(
        &self,
        account: AccountId,
        targets: &[FundingTarget],
    ) -> PortResult<FundingView> {
        self.funding_view(account, targets).await
    }

    async fn set_pace(
        &self,
        account: AccountId,
        campaign: CampaignId,
        preset: PacePreset,
        custom_ceiling_cents_per_hour: Option<u32>,
        operation: OperationId,
    ) -> PortResult<()> {
        self.change_pace(
            account,
            campaign,
            preset,
            custom_ceiling_cents_per_hour,
            operation,
        )
        .await
    }

    async fn allocation_replay(
        &self,
        account: AccountId,
        session: SessionId,
        operation: OperationId,
        amount_cents: u32,
    ) -> PortResult<AllocationReplay> {
        self.replay_of_allocation(account, session, operation, amount_cents)
            .await
    }

    async fn allocate(
        &self,
        account: AccountId,
        session: SessionId,
        amount_cents: u32,
        operation: OperationId,
    ) -> PortResult<()> {
        self.allocate_to_table(account, session, amount_cents, operation)
            .await
    }

    async fn statements(
        &self,
        account: AccountId,
        cursor: Option<&str>,
    ) -> PortResult<StatementsView> {
        self.statement_view(account, StatementFilter::All, &[], cursor)
            .await
    }

    async fn statements_filtered(
        &self,
        account: AccountId,
        filter: StatementFilter,
        ranges: &[InstantRange],
        cursor: Option<&str>,
    ) -> PortResult<StatementsView> {
        self.statement_view(account, filter, ranges, cursor).await
    }

    async fn account_stats(&self, account: AccountId, _now_ms: u64) -> PortResult<AccountStats> {
        self.money_stats(account).await
    }

    async fn operator_account_totals(
        &self,
        _account: AccountId,
    ) -> PortResult<(u64, u64, Option<u64>)> {
        crate::ports::unavailable("F")
    }

    async fn closure_blockers(&self, account: AccountId) -> PortResult<Vec<ClosureBlocker>> {
        self.money_closure_blockers(account).await
    }

    async fn operator_summary(&self) -> PortResult<FinanceSummary> {
        crate::ports::unavailable("F")
    }

    async fn operator_balance(&self, _account: AccountId) -> PortResult<u64> {
        crate::ports::unavailable("F")
    }

    /// The operator's view of one account's open reviews (#1974): each external refund the
    /// available credit could not cover shows as a pending refund line carrying its open
    /// shortfall. The journal lines and the refundable lots are not read yet, so that list is
    /// empty.
    async fn operator_ledger(
        &self,
        account: AccountId,
    ) -> PortResult<(Vec<LedgerEntry>, Vec<RefundableLot>)> {
        let service = self.acquire().await?;
        let reviews = service
            .open_account_reviews(PayerId::from_array(*account.as_bytes()))
            .await
            .map_err(|_| PortError::Unavailable)?;
        let entries = reviews
            .into_iter()
            .map(|review| {
                // A malformed row is refused, never shown with a wrapped or defaulted amount.
                let open = review.open_micro_dollars().ok_or(PortError::Unavailable)?;
                let at_ms =
                    u64::try_from(review.raised_at_ms).map_err(|_| PortError::Unavailable)?;
                Ok(LedgerEntry {
                    entry_id: format!("review:{}:{}", review.processor, review.refund_ref),
                    at_ms,
                    kind: LedgerKind::Refund,
                    campaign_name: None,
                    retail_micro_dollars: open,
                    table_fee_micro_dollars: 0,
                    multiplier_permille: 1000,
                    provider: Some(review.processor),
                    provider_cost_micro_dollars: 0,
                    price_version: String::new(),
                    status: LineStatus::Pending,
                })
            })
            .collect::<PortResult<Vec<_>>>()?;
        Ok((entries, Vec::new()))
    }

    async fn refund(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _lot_id: &str,
        _amount_cents: u32,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn goodwill_credit(
        &self,
        _act: OperatorAct,
        _account: AccountId,
        _amount_cents: u32,
        _support_case: &str,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn disputes(&self) -> PortResult<Vec<DisputeRow>> {
        crate::ports::unavailable("F")
    }

    /// Every account's review rows the search names (#1974), read on the finance connection
    /// (`df_finance` may read `finance.account_review`). A malformed row answers `Unavailable`.
    async fn account_reviews(
        &self,
        search: AccountReviewSearch,
    ) -> PortResult<Vec<df_account_app::wire::AccountReviewView>> {
        use df_account_app::wire::{AccountReviewReason, AccountReviewView};
        use df_commerce::hold_back::{ReviewReason, ReviewStatus};
        let after = match search.after {
            Some((at, processor, refund_ref)) => Some((
                i64::try_from(at).map_err(|_| PortError::Unavailable)?,
                processor,
                refund_ref,
            )),
            None => None,
        };
        let query = df_finance::refunds::ReviewQuery {
            payer: search
                .account
                .map(|account| PayerId::from_array(*account.as_bytes())),
            refund_ref: search.refund_ref,
            include_resolved: search.include_resolved,
            after,
            limit: search.limit,
        };
        let service = self.acquire().await?;
        let rows = service
            .account_reviews(&query)
            .await
            .map_err(|_| PortError::Unavailable)?;
        rows.into_iter()
            .map(|review| {
                Ok(AccountReviewView {
                    account_id: review.payer.hex(),
                    lot_id: review.lot.hex(),
                    reason: match review.reason {
                        ReviewReason::ExternalRefundOverAvailable => {
                            AccountReviewReason::ExternalRefundOverAvailable
                        }
                        ReviewReason::DisputeCorrectionUnbooked => {
                            AccountReviewReason::DisputeCorrectionUnbooked
                        }
                    },
                    shortfall_micro_dollars: review.shortfall_micro_dollars,
                    resolved_micro_dollars: review.resolved_micro_dollars,
                    open: review.status == ReviewStatus::Open,
                    raised_at_ms: u64::try_from(review.raised_at_ms)
                        .map_err(|_| PortError::Unavailable)?,
                    processor: review.processor,
                    refund_ref: review.refund_ref,
                    release_unavailable: Some(
                        df_account_app::wire::REVIEW_RELEASE_UNAVAILABLE.to_owned(),
                    ),
                })
            })
            .collect()
    }

    async fn dispute_evidence(
        &self,
        _act: OperatorAct,
        _dispute_id: &str,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }

    async fn reconciliation(&self) -> PortResult<ReconciliationView> {
        crate::ports::unavailable("F")
    }

    async fn providers(&self) -> PortResult<Vec<ProviderRow>> {
        crate::ports::unavailable("F")
    }

    async fn switch_provider(
        &self,
        _act: OperatorAct,
        _provider_id: &str,
        _switch: ProviderSwitch,
    ) -> PortResult<ActionOutcome> {
        crate::ports::unavailable("F")
    }
}

#[cfg(test)]
mod tests {
    fn published_prices(page: &str) -> Vec<(super::CustomerPace, u64)> {
        page.split("class=\"pace-item\"")
            .skip(1)
            .map(|block| {
                let block = block.split("</div>").next().unwrap();
                let field = |class: &str| {
                    block
                        .split(&format!("class=\"{class}\">"))
                        .nth(1)
                        .unwrap()
                        .split("</p>")
                        .next()
                        .unwrap()
                };
                let name = serde_json::from_value(serde_json::json!(field("pace-name"))).unwrap();
                let dollars: u64 = field("sum-big").strip_prefix('$').unwrap().parse().unwrap();
                assert_eq!(field("pace-per"), "per table-hour, at most");
                (name, dollars.checked_mul(1_000_000).unwrap())
            })
            .collect()
    }

    #[test]
    fn fundingwire_cancel_refuses_a_non_host_and_keeps_other_outcomes() {
        use df_finance::host_funding::Error;
        use df_portal::app_api::ports::PortError;
        // Not the host, or not a lobby, is a refusal, as it was when the session was cancelled
        // first; every other outcome keeps the host-funding mapping.
        assert!(matches!(
            super::cancel_lobby_error(Error::NotHost),
            PortError::Forbidden
        ));
        assert!(matches!(
            super::cancel_lobby_error(Error::Closed),
            PortError::Refused(df_account_app::wire::Refusal::TableAlreadyOpen)
        ));
        assert!(matches!(
            super::cancel_lobby_error(Error::NotInLobby),
            PortError::Refused(df_account_app::wire::Refusal::TableRunning)
        ));
    }

    #[test]
    fn fundingwire_customer_config_matches_the_three_published_pace_blocks() {
        let config =
            super::CustomerPrices::parse(include_bytes!("../../../content/customer-prices.json"))
                .unwrap();
        let page = include_str!("../../../docs/pricing/index.html");
        let published = published_prices(page);
        assert_eq!(published.len(), 3);
        for price in &config.prices {
            assert_eq!(
                published
                    .iter()
                    .filter(|(name, _)| *name == price.name)
                    .count(),
                1
            );
            assert_eq!(
                published
                    .iter()
                    .find(|(name, _)| *name == price.name)
                    .unwrap()
                    .1,
                price.micro_dollars_per_hour
            );
        }
    }

    #[test]
    fn fundingwire_customer_config_rejects_duplicate_missing_and_unknown_prices() {
        let bytes = include_str!("../../../content/customer-prices.json");
        assert!(
            super::CustomerPrices::parse(bytes.replace("Cinematic", "Story").as_bytes()).is_err()
        );
        assert!(
            super::CustomerPrices::parse(bytes.replace("Cinematic", "Custom").as_bytes()).is_err()
        );
    }

    #[test]
    fn customer_prices_are_unapproved_unless_the_catalog_says_approved() {
        let bytes = include_str!("../../../content/customer-prices.json");
        assert!(
            !super::CustomerPrices::parse(bytes.as_bytes())
                .unwrap()
                .approved
        );
        let approved = bytes.replacen("\"approved\": false", "\"approved\": true", 1);
        assert!(
            super::CustomerPrices::parse(approved.as_bytes())
                .unwrap()
                .approved
        );
        let unmarked = bytes.replacen("\"approved\": false,", "", 1);
        assert!(
            !super::CustomerPrices::parse(unmarked.as_bytes())
                .unwrap()
                .approved
        );
    }

    #[test]
    fn the_email_grant_key_is_hmac_sha256_of_the_normalized_address() {
        let key = df_customer::EmailGrantKey::new([0x33; 32]);
        assert_eq!(
            df_commerce::finance_ids::hex(&key.digest("robin@example.test")),
            "38ca89bd0e9092d002de54e0f1320b0565ea6c111f2f0f7d071b21f77222d61b"
        );
        assert_ne!(
            key.digest("robin@example.test"),
            df_customer::EmailGrantKey::new([0x34; 32]).digest("robin@example.test")
        );
    }
}
