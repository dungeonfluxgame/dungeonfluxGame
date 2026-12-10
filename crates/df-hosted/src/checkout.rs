//! Hosted checkout persists receipts; only verified processor webhooks settle Stripe purchases.
//!
//! Owned boundary: `CheckoutPort` (df-portal) is the port for buying credit; `Stripe` and
//! `Paypal` here are its private adapters, enabled by `DF_STRIPE_*` and `DF_PAYPAL_*` (either or
//! both may be active simultaneously; `Profile::Development` falls back to dev checkout when both
//! are unset). `df_commerce::ports::PaymentGateway`
//! is the subscription-billing gateway (subscriptions, invoices) and does not model one-time credit
//! top-ups, so it is not used here.

use std::sync::Arc;

#[cfg(test)]
use df_account_app::wire::CheckoutStatus;
use df_account_app::wire::{CheckoutCreated, CheckoutView, CreditOffers};
use df_auth::throttle::ThrottlePolicy;
use df_portal::app_api::ports::{CheckoutPort, FinancePort, PortError, PortResult};
use df_types::{AccountId, CheckoutId, OperationId};

use crate::{config::Profile, database::Connection, finance::Finance};

mod creation_limit;
mod paypal;
mod paypal_provider;
mod paypal_settings;
mod paypal_webhook;
mod processor;
mod provider;
mod settings;
mod settlement;
mod stripe;
mod webhook;

/// A payment processor, by the name recorded in the claim row and the receipts.
///
/// Registering a processor is one entry in [`Processor::KNOWN`] (its name and receipt table), the
/// adapter pushed onto `Checkout::processors` (which mounts its routes), the line that tells
/// configuration whether it is set up and, in the browser, one row of its checkout host table.
/// Its receipt table has the columns every receipt table has (`operation_id`, `account_id`,
/// `request_id`, `amount_cents`, `redirect_url`, `is_test_mode`, `created_at`) and a generated
/// `status` column; selection, claims, replays and status read nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Processor {
    name: &'static str,
    /// What the customer reads on the payment form.
    label: &'static str,
    /// The receipt table in the `hosted` schema.
    table: &'static str,
}

impl Processor {
    pub(crate) const STRIPE: Self = Self {
        name: "stripe",
        label: "Card",
        table: "stripe_checkout",
    };
    pub(crate) const PAYPAL: Self = Self {
        name: "paypal",
        label: "PayPal",
        table: "paypal_checkout",
    };
    /// The development profile's checkout with no processor behind it. It is never configured.
    pub(crate) const DEVELOPMENT: Self = Self {
        name: "development",
        label: "Test payment",
        table: "development_receipt",
    };
    /// Every processor this build can host, for resolving a stored or configured name and for
    /// reading receipts of a processor that is no longer configured.
    const KNOWN: &'static [Self] = &[Self::STRIPE, Self::PAYPAL, Self::DEVELOPMENT];

    /// The name stored in claim rows and offered to the customer as a payment method id.
    pub(crate) fn name(self) -> &'static str {
        self.name
    }

    /// The processor stored under `name`; one this build does not know is `unknown`, which no
    /// adapter answers to.
    fn named(name: &str) -> Self {
        Self::KNOWN
            .iter()
            .find(|processor| processor.name == name)
            .copied()
            .unwrap_or(Self {
                name: "unknown",
                label: "",
                table: "",
            })
    }
}

pub(crate) use paypal_settings::Settings as PaypalSettings;
pub(crate) use settings::Settings;

/// The running capture-retry sweep; dropping it stops the sweep.
pub(crate) struct SweepWorker(tokio::task::JoinHandle<()>);

impl Drop for SweepWorker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Orders retried per sweep pass.
const SWEEP_BATCH: usize = 10;

impl Checkout {
    /// Re-reads whether new purchases are open (the effective published price version is approved).
    async fn refresh_purchases_open(&self) -> bool {
        let open = self.finance.new_purchases_allowed().await.unwrap_or(false);
        self.purchases_open
            .store(open, std::sync::atomic::Ordering::Relaxed);
        open
    }

    /// Runs [`Self::sweep`] every `interval` until the handle is dropped, so an approved order
    /// whose capture hit a transient error is captured without the customer or a webhook returning.
    pub(crate) fn spawn_sweep(&self, interval: std::time::Duration) -> SweepWorker {
        let checkout = self.clone();
        SweepWorker(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                checkout.refresh_purchases_open().await;
                checkout.sweep(SWEEP_BATCH).await;
            }
        }))
    }
}

/// The inbound payment routes of every processor. Configured processors serve their full
/// webhook/return flows; unconfigured processors stay mounted and fail closed with
/// `503 Service Unavailable` so callbacks never fall through to 404 or the SPA shell.
pub(crate) fn router(checkout: Checkout) -> axum::Router {
    let mut router = checkout
        .processors
        .iter()
        .fold(axum::Router::new(), |router, adapter| {
            router.merge(adapter.routes(checkout.clone()))
        });
    if checkout.stripe.is_none() {
        router = router.merge(webhook::router(checkout.clone()));
    }
    if checkout.paypal.is_none() {
        router = router.merge(paypal_webhook::router(checkout));
    }
    router
}

#[derive(Clone)]
pub(crate) struct Checkout {
    development: Option<Arc<tokio::sync::Mutex<Connection>>>,
    stripe: Option<Arc<stripe::Stripe>>,
    paypal: Option<Arc<paypal::Paypal>>,
    finance: Finance,
    creation_limit: Arc<creation_limit::CreationLimit>,
    /// Whether new purchases are open (the effective published price version is approved), as last
    /// read. `offers` reports it; `create` re-reads it for every new request and the sweep
    /// refreshes it.
    purchases_open: Arc<std::sync::atomic::AtomicBool>,
    /// The configured processors behind the owned `CheckoutProcessor` port, in dispatch order.
    processors: Vec<Arc<dyn processor::CheckoutProcessor>>,
}

impl Checkout {
    /// Composes checkout for `profile`. `creation_policy` is the per-account creation window
    /// (`checkout_per_account` in `content/portal.json`), applied before any processor call.
    pub(crate) async fn configured(
        profile: Profile,
        connection: Connection,
        finance: Finance,
        settings: Option<Settings>,
        origin: &str,
        creation_policy: ThrottlePolicy,
    ) -> PortResult<Self> {
        let creation_limit = Arc::new(creation_limit::CreationLimit::new(creation_policy));
        let purchases_open = Arc::new(std::sync::atomic::AtomicBool::new(
            finance.new_purchases_allowed().await.unwrap_or(false),
        ));
        if let Some(settings) = settings {
            let provider = provider::Provider::new(settings, origin).map_err(|error| {
                error.audit();
                PortError::Unavailable
            })?;
            let stripe = Arc::new(stripe::Stripe {
                connection: tokio::sync::Mutex::new(connection),
                gateway: Arc::new(provider),
                creations: Arc::new(std::sync::Mutex::new(stripe::CreationState::default())),
            });
            return Ok(Self {
                development: None,
                paypal: None,
                processors: vec![stripe.clone()],
                stripe: Some(stripe),
                finance,
                creation_limit,
                purchases_open,
            });
        }
        let development = if profile == Profile::Development {
            Some(Arc::new(tokio::sync::Mutex::new(connection)))
        } else {
            None
        };
        Ok(Self {
            development,
            stripe: None,
            paypal: None,
            finance,
            creation_limit,
            purchases_open,
            processors: Vec::new(),
        })
    }

    /// Mounts PayPal checkout when `settings` is present; otherwise records why it is absent.
    /// A configured PayPal replaces the development checkout and shares the Stripe creation claims;
    /// with Stripe also configured, the customer chooses between them.
    pub(crate) fn with_paypal(
        self,
        connection: Connection,
        settings: Option<PaypalSettings>,
        origin: &str,
    ) -> PortResult<Self> {
        if let Some(settings) = settings {
            let provider = paypal_provider::Provider::new(settings, origin).map_err(|error| {
                error.audit_for("paypal");
                PortError::Unavailable
            })?;
            return Ok(self.with_paypal_gateway(connection, Arc::new(provider)));
        } else {
            df_observe::record_audit_line(
                "hosted.paypal_not_configured",
                "HOSTED paypal_not_configured reason=DF_PAYPAL_CLIENT_ID_unset".to_owned(),
            );
        }
        Ok(self)
    }

    /// Mounts PayPal checkout over any `OrderGateway`: the HTTP adapter in production, a faithful
    /// in-memory fake in tests. A configured PayPal replaces the development checkout and shares
    /// the Stripe creation claims.
    fn with_paypal_gateway(
        mut self,
        connection: Connection,
        provider: Arc<dyn processor::OrderGateway>,
    ) -> Self {
        let creations = self.stripe.as_ref().map_or_else(
            || Arc::new(std::sync::Mutex::new(stripe::CreationState::default())),
            |stripe| Arc::clone(&stripe.creations),
        );
        self.development = None;
        let paypal = Arc::new(paypal::Paypal {
            connection: tokio::sync::Mutex::new(connection),
            provider,
            creations,
        });
        self.processors.push(paypal.clone());
        self.paypal = Some(paypal);
        self
    }

    /// Retries approved-but-uncaptured orders on every configured processor; returns how many were
    /// attempted. `Hosted` runs this on an interval.
    pub(crate) async fn sweep(&self, batch: usize) -> usize {
        let mut attempted = 0;
        for adapter in &self.processors {
            attempted += adapter.sweep(&self.finance, batch).await;
        }
        attempted
    }

    /// The configured adapter for `which`.
    fn adapter(&self, which: Processor) -> Option<&dyn processor::CheckoutProcessor> {
        self.processors
            .iter()
            .find(|adapter| adapter.which() == which)
            .map(AsRef::as_ref)
    }

    pub(crate) async fn complete(
        &self,
        account: AccountId,
        checkout: CheckoutId,
    ) -> PortResult<()> {
        let connection = self
            .development
            .as_ref()
            .ok_or(PortError::Unavailable)?
            .lock()
            .await;
        let row = connection
            .client
            .query_opt(
                "SELECT amount_cents FROM hosted.development_receipt \
                 WHERE account_id = $1 AND operation_id = $2",
                &[&&account.as_bytes()[..], &&checkout.as_bytes()[..]],
            )
            .await
            .map_err(|_| PortError::Unavailable)?
            .ok_or(PortError::NotFound)?;
        let cents: i32 = row.try_get(0).map_err(|_| PortError::Unavailable)?;
        let cents = u32::try_from(cents).map_err(|_| PortError::Unavailable)?;
        let reference = df_commerce::finance_ids::hex(checkout.as_bytes());
        // A lost acknowledgement is safely replayed under the finance processor/payment key.
        self.finance.purchase(account, cents, &reference).await?;
        connection
            .client
            .execute(
                "UPDATE hosted.development_receipt SET paid = true \
                 WHERE account_id = $1 AND operation_id = $2",
                &[&&account.as_bytes()[..], &&checkout.as_bytes()[..]],
            )
            .await
            .map_err(|_| PortError::UnknownOutcome)?;
        Ok(())
    }
}

impl Checkout {
    /// A configured processor as the customer is offered it.
    fn method(processor: Processor) -> df_account_app::wire::PaymentMethod {
        df_account_app::wire::PaymentMethod {
            id: processor.name().to_owned(),
            label: processor.label.to_owned(),
        }
    }

    /// Enforces the FinCEN closed-loop per-account balance cap (`$500.00` pilot cap, strictly
    /// below the `$2,000.00` federal threshold) before creating a new checkout session.
    ///
    /// Counts the account's current deferred/available balance plus any currently pending checkouts
    /// across all known processors.
    async fn enforce_balance_cap(
        &self,
        connection: &Connection,
        account: AccountId,
        amount_cents: u32,
    ) -> PortResult<u64> {
        const _: () = assert!(
            df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD
                <= df_commerce::margin::FINCEN_CLOSED_LOOP_MAX_MICRO_USD
        );
        let addition_micro_usd = u64::from(amount_cents)
            .checked_mul(df_commerce::margin::MICRO_USD_PER_CENT)
            .ok_or(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange,
            ))?;
        let overview = self.finance.overview(account, false).await?;
        let balance = overview.balance;
        let current_micro_usd = balance
            .purchased_available_micro_dollars
            .saturating_add(balance.promotional_available_micro_dollars)
            .saturating_add(balance.allocated_micro_dollars)
            .saturating_add(balance.reserved_micro_dollars);
        let pending_micro_usd = pending_checkout_micro_usd(connection, account).await?;
        let projected_micro_usd = current_micro_usd
            .saturating_add(pending_micro_usd)
            .saturating_add(addition_micro_usd);
        if projected_micro_usd > df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD {
            df_observe::record_audit_line(
                "hosted.checkout_balance_cap_exceeded",
                format!(
                    "SPEND checkout_balance_cap_exceeded current_micro_usd={current_micro_usd} \
                     pending_micro_usd={pending_micro_usd} addition_micro_usd={addition_micro_usd} \
                     cap_micro_usd={}",
                    df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
                ),
            );
            return Err(PortError::Refused(
                df_account_app::wire::Refusal::AmountOutOfRange,
            ));
        }
        Ok(current_micro_usd)
    }

    /// The processor the customer chose among those configured. With one configured, no choice is
    /// needed; with several, none is guessed; a method that is not offered is refused.
    fn chosen(&self, method: Option<&str>) -> PortResult<Processor> {
        match (method, self.processors.as_slice()) {
            (Some(method), adapters) => adapters
                .iter()
                .map(|adapter| adapter.which())
                .find(|which| which.name() == method)
                .ok_or(PortError::Refused(
                    df_account_app::wire::Refusal::MethodNotChosen,
                )),
            (None, [only]) => Ok(only.which()),
            (None, _) => Err(PortError::Refused(
                df_account_app::wire::Refusal::MethodNotChosen,
            )),
        }
    }
}

impl CheckoutPort for Checkout {
    fn offers(&self) -> CreditOffers {
        let methods: Vec<df_account_app::wire::PaymentMethod> = if self.processors.is_empty() {
            self.development
                .iter()
                .map(|_| Processor::DEVELOPMENT)
                .map(Self::method)
                .collect()
        } else if !self
            .purchases_open
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            // No method while the price version is unapproved: the customer sees checkout as
            // unavailable instead of choosing a method and being refused.
            Vec::new()
        } else {
            self.processors
                .iter()
                .map(|adapter| Self::method(adapter.which()))
                .collect()
        };
        CreditOffers {
            is_test_mode: self
                .processors
                .first()
                .is_none_or(|adapter| adapter.is_test_mode()),
            methods,
            preset_amounts_cents: vec![1_000, 2_000, 5_000],
            custom_minimum_cents: 500,
            custom_maximum_cents: 50_000,
        }
    }

    async fn create(
        &self,
        account: AccountId,
        amount_cents: u32,
        operation: OperationId,
        method: Option<&str>,
    ) -> PortResult<CheckoutCreated> {
        let offers = self.offers();
        if !(offers.custom_minimum_cents..=offers.custom_maximum_cents).contains(&amount_cents) {
            return Err(PortError::Forbidden);
        }
        // An issued checkout replays from its stored receipt, whichever processor started it and
        // whether or not that processor is still configured; a replay never spends quota.
        if let Some(first) = self.processors.first() {
            let connection = first.connection().lock().await;
            if let Some((created, is_test_mode, is_replayable)) =
                processor::stored_checkout(&connection, account, operation, amount_cents).await?
            {
                if is_test_mode != first.is_test_mode() {
                    return Err(PortError::Forbidden);
                }
                // A page that is over (paid, voided, expired) is never handed back: the customer
                // starts a new attempt from a fresh operation.
                if !is_replayable {
                    return Err(PortError::Refused(
                        df_account_app::wire::Refusal::CheckoutEnded,
                    ));
                }
                return Ok(created);
            }
            // A new purchase waits for an approved price version that is in effect. A request that
            // already has a receipt (even one whose provider page was never stored) is a retry the
            // adapter recovers under its idempotency key, and the settlement of issued checkouts
            // never waits; the adapters re-check approval inside the receipt transaction for a
            // request that has none.
            let is_new = !processor::receipt_exists(&connection, account, operation).await?;
            if is_new && !self.refresh_purchases_open().await {
                df_observe::record_audit_line(
                    "hosted.checkout_prices_not_approved",
                    "SPEND checkout_prices_not_approved".to_owned(),
                );
                return Err(PortError::Forbidden);
            }
            let current_balance_micro_usd = if is_new {
                self.enforce_balance_cap(&connection, account, amount_cents)
                    .await?
            } else {
                0
            };
            // The customer chooses among the configured processors. A request stays with the
            // processor that first claimed it, in one cross-processor row, even after a
            // configuration change or across instances. A new receipt is admitted against the
            // account's window in the transaction that inserts it.
            let owner = processor::claim(
                &connection,
                account,
                operation,
                amount_cents,
                self.chosen(method),
            )
            .await?;
            drop(connection);
            let Some(adapter) = self.adapter(owner) else {
                df_observe::record_audit_line(
                    "hosted.checkout_processor_missing",
                    "HOSTED checkout_processor_missing".to_owned(),
                );
                return Err(PortError::Unavailable);
            };
            return adapter
                .create(
                    account,
                    amount_cents,
                    operation,
                    &self.creation_limit,
                    current_balance_micro_usd,
                )
                .await;
        }
        let Some(connection) = &self.development else {
            df_observe::record_audit_line(
                "hosted.payments_not_configured",
                "HOSTED payments_not_configured".to_owned(),
            );
            return Err(PortError::Unavailable);
        };
        if method.is_some_and(|method| method != Processor::DEVELOPMENT.name()) {
            return Err(PortError::Forbidden);
        }
        let mut connection = connection.lock().await;
        let current_balance_micro_usd =
            if !processor::receipt_exists(&connection, account, operation).await? {
                self.enforce_balance_cap(&connection, account, amount_cents)
                    .await?
            } else {
                0
            };
        let token = df_customer::SecretToken::generate().map_err(|_| PortError::Unavailable)?;
        let digest =
            df_commerce::finance_ids::unhex(&token.text()).ok_or(PortError::Unavailable)?;
        let id = digest.get(..16).ok_or(PortError::Unavailable)?;
        let cents = i32::try_from(amount_cents).map_err(|_| PortError::Unavailable)?;
        let unknown = |_| PortError::UnknownOutcome;
        // The same admission as a processor's: lock the account, replay or claim and count, insert,
        // all in one transaction.
        let transaction = connection.client.transaction().await.map_err(unknown)?;
        let row = match processor::lookup(
            &transaction,
            "development_receipt",
            account,
            operation,
            "5 hours",
        )
        .await
        .map_err(admission_error)?
        {
            Some(row) => row,
            None => {
                processor::bind(
                    &transaction,
                    account,
                    operation,
                    amount_cents,
                    Processor::DEVELOPMENT,
                )
                .await
                .map_err(admission_error)?;
                processor::admit(&transaction, account, operation, &self.creation_limit)
                    .await
                    .map_err(admission_error)?;
                processor::require_within_balance_cap(
                    &transaction,
                    account,
                    current_balance_micro_usd,
                    amount_cents,
                )
                .await
                .map_err(admission_error)?;
                let redirect = format!("/app/dev/checkouts/{}", df_commerce::finance_ids::hex(id));
                transaction
                    .query_one(
                        "INSERT INTO hosted.development_receipt\
                         (operation_id,account_id,request_id,amount_cents,redirect_url) \
                         VALUES($1,$2,$3,$4,$5) \
                         RETURNING operation_id,amount_cents,redirect_url,is_test_mode,true",
                        &[
                            &id,
                            &&account.as_bytes()[..],
                            &&operation.as_bytes()[..],
                            &cents,
                            &redirect,
                        ],
                    )
                    .await
                    .map_err(unknown)?
            }
        };
        transaction.commit().await.map_err(unknown)?;
        let original: i32 = row.try_get(1).map_err(|_| PortError::Unavailable)?;
        if original != cents {
            return Err(PortError::Forbidden);
        }
        let id: Vec<u8> = row.try_get(0).map_err(|_| PortError::Unavailable)?;
        Ok(CheckoutCreated {
            checkout_id: df_commerce::finance_ids::hex(&id),
            redirect_url: row.try_get(2).map_err(|_| PortError::Unavailable)?,
        })
    }

    async fn status(&self, account: AccountId, checkout: CheckoutId) -> PortResult<CheckoutView> {
        if let Some(first) = self.processors.first() {
            // Receipts of a processor that is no longer configured still answer.
            let connection = first.connection().lock().await;
            return processor::stored_status(&connection, account, checkout).await;
        }
        let connection = self
            .development
            .as_ref()
            .ok_or(PortError::Unavailable)?
            .lock()
            .await;
        processor::stored_status(&connection, account, checkout).await
    }
}

/// Total micro-USD of currently pending checkouts for `account` across all known processors.
async fn pending_checkout_micro_usd(
    connection: &Connection,
    account: AccountId,
) -> PortResult<u64> {
    let union_sql = Processor::KNOWN
        .iter()
        .map(|processor| {
            format!(
                "SELECT amount_cents::bigint AS amount_cents FROM hosted.{} \
                 WHERE account_id = $1 AND status = 'pending'",
                processor.table
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let query = format!("SELECT coalesce(sum(amount_cents), 0)::bigint FROM ({union_sql}) p");
    let row = connection
        .client
        .query_one(&query, &[&&account.as_bytes()[..]])
        .await
        .map_err(|_| PortError::Unavailable)?;
    let pending_cents: i64 = row.try_get(0).map_err(|_| PortError::Unavailable)?;
    let pending_cents = u64::try_from(pending_cents).unwrap_or(0);
    Ok(pending_cents.saturating_mul(df_commerce::margin::MICRO_USD_PER_CENT))
}

/// What a refused admission of a development checkout means to the caller, as for a processor's.
fn admission_error(error: provider::Error) -> PortError {
    match error {
        provider::Error::AtCapacity => {
            df_observe::record_audit_line(
                "hosted.checkout_throttled",
                "SPEND checkout_throttled".to_owned(),
            );
            PortError::Throttled
        }
        provider::Error::InProgress => PortError::Busy,
        provider::Error::Mismatch => PortError::Forbidden,
        provider::Error::BalanceCapExceeded => {
            PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)
        }
        _ => PortError::UnknownOutcome,
    }
}

#[cfg(test)]
mod paypal_tests;
#[cfg(test)]
mod tests;
