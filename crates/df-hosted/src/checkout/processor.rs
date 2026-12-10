//! The owned ports between hosted checkout and the payment processors.
//!
//! `CheckoutProcessor` is what `Checkout` calls to start and recover a credit purchase and to
//! mount a processor's routes; claims, replays and status are neutral reads over the claim row and
//! the receipts. `Stripe` and `Paypal` are its adapters, enabled by `DF_STRIPE_*` and
//! `DF_PAYPAL_*` (either or both may be configured at once). Processor wire types stay inside the
//! adapters.

use std::{future::Future, pin::Pin};

use axum::http::HeaderMap;

use df_account_app::wire::{CheckoutCreated, CheckoutStatus, CheckoutView};
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::{AccountId, CheckoutId, OperationId};

use super::{
    Checkout, Processor,
    creation_limit::CreationLimit,
    paypal_provider::{Capture, Order},
    provider::{Error, IntentSession, Session},
};
use crate::{database::Connection, finance::Finance};

/// A boxed future, so the port can be held as `dyn` and a processor added without a new match arm.
pub(super) type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One payment processor behind hosted checkout. Registering a processor is adding its adapter to
/// `Checkout`; selection, routing and claims read these methods and nothing else.
pub(super) trait CheckoutProcessor: Send + Sync {
    /// Which processor this adapter is.
    fn which(&self) -> Processor;

    /// Whether the adapter runs against the processor's test mode or sandbox.
    fn is_test_mode(&self) -> bool;

    /// The adapter's receipt database connection, for the neutral reads of [`stored_checkout`]
    /// and [`stored_status`] and the claim row of [`claim`].
    fn connection(&self) -> &tokio::sync::Mutex<Connection>;

    /// Starts the checkout this request owns. A new receipt is admitted against the account's
    /// window in the same transaction as its insert; the caller has already replayed an issued one.
    fn create<'a>(
        &'a self,
        account: AccountId,
        amount_cents: u32,
        request: OperationId,
        limit: &'a CreationLimit,
    ) -> Boxed<'a, PortResult<CheckoutCreated>>;

    /// Retries payments the processor approved but the receipt never settled, up to `batch`;
    /// returns how many were attempted. Run on an interval so a transient processor error never
    /// strands a payment.
    fn sweep<'a>(&'a self, finance: &'a Finance, batch: usize) -> Boxed<'a, usize>;

    /// The processor's inbound routes (webhooks and browser returns), bound to `checkout`.
    fn routes(&self, checkout: Checkout) -> axum::Router;
}

/// The settlement port beside `CheckoutProcessor`: the PayPal Orders v2 calls that start, capture
/// and read an order and a capture, and verify a webhook's signature. `paypal_provider::Provider`
/// is the HTTP adapter; tests use a faithful in-memory fake, so settlement is exercised without
/// PayPal.
pub(super) trait OrderGateway: Send + Sync {
    /// Whether the gateway talks to PayPal's sandbox.
    fn is_test_mode(&self) -> bool;

    /// Creates an order for `operation` and returns `(order id, approval URL)`.
    fn create<'a>(
        &'a self,
        operation: &'a str,
        cents: u32,
    ) -> Boxed<'a, Result<(String, String), Error>>;

    /// Captures an approved order, idempotently under `operation`.
    fn capture<'a>(&'a self, order: &'a str, operation: &'a str)
    -> Boxed<'a, Result<Order, Error>>;

    /// Reads the order from PayPal, the authority for what was captured.
    fn inspect<'a>(&'a self, order: &'a str) -> Boxed<'a, Result<Order, Error>>;

    /// Reads one capture from PayPal: the authority for which order a refund or dispute concerns.
    fn lookup_capture<'a>(&'a self, capture: &'a str) -> Boxed<'a, Result<Capture, Error>>;

    /// Verifies a webhook delivery's signature over its exact raw JSON body bytes; a failed call
    /// is distinct from a bad signature.
    fn verify<'a>(
        &'a self,
        headers: &'a HeaderMap,
        raw_body: &'a [u8],
    ) -> Boxed<'a, Result<(), Error>>;
}

/// The settlement port of the Stripe adapter: Checkout Sessions calls and webhook signature
/// verification. `provider::Provider` is the HTTP adapter; tests use a faithful in-memory fake.
pub(super) trait SessionGateway: Send + Sync {
    /// Whether the gateway uses Stripe's test mode.
    fn is_test_mode(&self) -> bool;

    /// Whether `header` is a valid signature over `body` at `now_s`.
    fn verifies(&self, header: &str, body: &[u8], now_s: u64) -> bool;

    /// Creates a payment session for `operation`, idempotently under `operation`.
    fn create<'a>(&'a self, operation: &'a str, cents: u32) -> Boxed<'a, Result<Session, Error>>;

    /// What Stripe now says became of a payment (refunds and disputes), for the recovery sweep.
    fn intent_state<'a>(
        &'a self,
        intent: &'a str,
    ) -> Boxed<'a, Result<super::provider::IntentState, Error>>;

    /// The payment intent of one charge, for a dispute that names only the charge.
    fn intent_for_charge<'a>(&'a self, charge: &'a str)
    -> Boxed<'a, Result<Option<String>, Error>>;

    /// One checkout session as Stripe reports it now, for receipts no notification settled.
    fn retrieve<'a>(
        &'a self,
        session: &'a str,
    ) -> Boxed<'a, Result<super::provider::RetrievedSession, Error>>;

    /// The checkout session that created `intent`; `None` when it is not one of this
    /// deployment's (a charge the Stripe account took for something else).
    fn session_for_intent<'a>(
        &'a self,
        intent: &'a str,
    ) -> Boxed<'a, Result<Option<IntentSession>, Error>>;
}

/// Resolves the processor that owns `(account, request)`: the one recorded in the claim row, else
/// `selected`. Nothing is written here; the row is written with the receipt (`bind`) in one
/// transaction, so two instances with different selections cannot both start the request.
/// `Forbidden` when a replay changes the recorded amount.
pub(super) async fn claim(
    connection: &Connection,
    account: AccountId,
    request: OperationId,
    amount_cents: u32,
    selected: PortResult<Processor>,
) -> PortResult<Processor> {
    let unavailable = |_| PortError::Unavailable;
    let cents = i32::try_from(amount_cents).map_err(|_| PortError::Forbidden)?;
    let row = connection
        .client
        .query_opt(
            "SELECT provider,amount_cents FROM hosted.checkout_provider \
             WHERE account_id=$1 AND request_id=$2",
            &[&&account.as_bytes()[..], &&request.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    let Some(row) = row else {
        // No claim yet: the customer's choice, which may be none or one that is not offered.
        return selected;
    };
    if row.try_get::<_, i32>(1).map_err(unavailable)? != cents {
        return Err(PortError::Forbidden);
    }
    let owner: String = row.try_get(0).map_err(unavailable)?;
    Ok(Processor::named(&owner))
}

/// Records `owner` in the claim row inside the receipt's own transaction, so a refused or failed
/// creation leaves no claim behind. Another instance that claimed the request for another
/// processor first makes this `InProgress` (the caller retries and replays to the owner).
pub(super) async fn bind(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    request: OperationId,
    amount_cents: u32,
    owner: Processor,
) -> Result<(), Error> {
    let cents = i32::try_from(amount_cents).map_err(|_| Error::Mismatch)?;
    let name = owner.name();
    transaction
        .execute(
            "INSERT INTO hosted.checkout_provider(account_id,request_id,provider,amount_cents) \
             VALUES($1,$2,$3,$4) ON CONFLICT(account_id,request_id) DO NOTHING",
            &[
                &&account.as_bytes()[..],
                &&request.as_bytes()[..],
                &name,
                &cents,
            ],
        )
        .await
        .map_err(Error::Database)?;
    let row = transaction
        .query_one(
            "SELECT provider,amount_cents FROM hosted.checkout_provider \
             WHERE account_id=$1 AND request_id=$2",
            &[&&account.as_bytes()[..], &&request.as_bytes()[..]],
        )
        .await
        .map_err(Error::Database)?;
    if row.try_get::<_, i32>(1).map_err(Error::Database)? != cents {
        return Err(Error::Mismatch);
    }
    if row.try_get::<_, String>(0).map_err(Error::Database)? != name {
        return Err(Error::InProgress);
    }
    Ok(())
}

/// The checkout this request already issued, from whichever processor started it, even one no
/// longer configured, with whether it was issued in test mode: a replay returns the stored address
/// and never spends quota. `Forbidden` when the replay changes the amount; `Ok(None)` when
/// nothing was issued yet. The last flag says whether that page can still be used. A processor
/// adds one arm to the query.
pub(super) async fn stored_checkout(
    connection: &Connection,
    account: AccountId,
    request: OperationId,
    amount_cents: u32,
) -> PortResult<Option<(CheckoutCreated, bool, bool)>> {
    let unavailable = |_| PortError::Unavailable;
    let cents = i32::try_from(amount_cents).map_err(|_| PortError::Forbidden)?;
    let query = Processor::KNOWN
        .iter()
        .map(|processor| {
            format!(
                "SELECT operation_id,amount_cents,redirect_url,is_test_mode,replayable \
                 FROM hosted.{} WHERE account_id=$1 AND request_id=$2 AND redirect_url IS NOT NULL",
                processor.table
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let row = connection
        .client
        .query_opt(
            &query,
            &[&&account.as_bytes()[..], &&request.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.try_get::<_, i32>(1).map_err(unavailable)? != cents {
        return Err(PortError::Forbidden);
    }
    let operation: Vec<u8> = row.try_get(0).map_err(unavailable)?;
    Ok(Some((
        CheckoutCreated {
            checkout_id: df_commerce::finance_ids::hex(&operation),
            redirect_url: row.try_get(2).map_err(unavailable)?,
        },
        row.try_get(3).map_err(unavailable)?,
        row.try_get(4).map_err(unavailable)?,
    )))
}

/// Whether any processor holds a receipt for this request, issued or not (a receipt committed
/// before the provider's page was stored has no redirect yet). Such a request is a retry the
/// adapter recovers under its idempotency key, not a new purchase.
pub(super) async fn receipt_exists(
    connection: &Connection,
    account: AccountId,
    request: OperationId,
) -> PortResult<bool> {
    let query = Processor::KNOWN
        .iter()
        .map(|processor| {
            format!(
                "SELECT 1 FROM hosted.{} WHERE account_id=$1 AND request_id=$2",
                processor.table
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    connection
        .client
        .query_opt(
            &query,
            &[&&account.as_bytes()[..], &&request.as_bytes()[..]],
        )
        .await
        .map(|row| row.is_some())
        .map_err(|_| PortError::Unavailable)
}

/// Refuses a new receipt unless the effective published price version is approved, read inside the
/// receipt's own transaction so a proposed version taking effect mid-request cannot admit a
/// purchase.
pub(super) async fn require_approved_prices(
    transaction: &tokio_postgres::Transaction<'_>,
) -> Result<(), Error> {
    let proposed = transaction
        .query_opt(
            concat!(
                "SELECT proposed_pilot FROM finance.price_version ",
                "WHERE status = 'published' AND currency = 'USD' ",
                "AND effective_from_ms <= (extract(epoch FROM now()) * 1000)::bigint ",
                "ORDER BY effective_from_ms DESC, price_version_id DESC LIMIT 1"
            ),
            &[],
        )
        .await
        .map_err(Error::Database)?
        .map_or(Ok(true), |row| row.try_get::<_, bool>(0))
        .map_err(Error::Database)?;
    if proposed {
        return Err(Error::PricesNotApproved);
    }
    Ok(())
}

/// Authoritative `(current_liability_micro_usd, open_checkouts_micro_usd)` for `account`, read in
/// one SQL statement (one consistent MVCC snapshot) across all lot-scoped credit liability buckets
/// (`2110`, `2120`, `2130`, `2140`, `2150`, `2160`, `2210`, `2220`, `2230`, `2500`) and all
/// still-capturable (`replayable`) receipts across every known processor (including
/// cancelled-but-unclosed PayPal orders that PayPal can still capture).
pub(super) async fn account_exposure_micro_usd(
    client: &impl tokio_postgres::GenericClient,
    account: AccountId,
) -> Result<(u64, u64), Error> {
    let union_sql = Processor::KNOWN
        .iter()
        .map(|processor| {
            format!(
                "SELECT amount_cents::bigint AS amount_cents FROM hosted.{} \
                 WHERE account_id = $1 AND replayable",
                processor.table
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let query = format!(
        "SELECT ({}) AS current_micro_usd, \
         (SELECT coalesce(sum(amount_cents), 0)::bigint FROM ({union_sql}) p) AS pending_cents",
        df_finance::service::PAYER_TOTAL_LIABILITY_SQL
    );
    let row = client
        .query_one(&query, &[&&account.as_bytes()[..]])
        .await
        .map_err(Error::Database)?;
    let current_raw: i64 = row.try_get(0).map_err(Error::Database)?;
    let pending_cents_raw: i64 = row.try_get(1).map_err(Error::Database)?;
    let current_micro_usd = u64::try_from(current_raw).map_err(|_| Error::BalanceCapExceeded)?;
    let pending_cents = u64::try_from(pending_cents_raw).map_err(|_| Error::BalanceCapExceeded)?;
    let pending_micro_usd = pending_cents
        .checked_mul(df_commerce::margin::MICRO_USD_PER_CENT)
        .ok_or(Error::BalanceCapExceeded)?;
    Ok((current_micro_usd, pending_micro_usd))
}

/// Enforces the closed-loop per-account balance cap (`$500.00` pilot cap, strictly below the
/// `$2,000.00` FinCEN ceiling) inside the per-account receipt transaction, after [`lookup`] has
/// serialized concurrent checkout attempts for `account`.
///
/// Queries the authoritative credit liability balance and all unclosed (`replayable`) receipts
/// inside this same transaction in a single MVCC snapshot, eliminating pre-lock TOCTOU races.
pub(super) async fn require_within_balance_cap(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    amount_cents: u32,
) -> Result<(), Error> {
    let cap_micro_usd = df_commerce::margin::clamped_balance_cap_micro_usd(
        df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
    );
    let addition_micro_usd = u64::from(amount_cents)
        .checked_mul(df_commerce::margin::MICRO_USD_PER_CENT)
        .ok_or(Error::BalanceCapExceeded)?;
    let (current_balance_micro_usd, pending_micro_usd) =
        account_exposure_micro_usd(transaction, account).await?;
    let projected = current_balance_micro_usd
        .checked_add(pending_micro_usd)
        .and_then(|total| total.checked_add(addition_micro_usd))
        .ok_or(Error::BalanceCapExceeded)?;
    if projected > cap_micro_usd {
        df_observe::record_audit_line(
            "hosted.checkout_balance_cap_exceeded",
            format!(
                "SPEND checkout_balance_cap_exceeded current_micro_usd={current_balance_micro_usd} \
                 pending_micro_usd={pending_micro_usd} addition_micro_usd={addition_micro_usd} \
                 cap_micro_usd={cap_micro_usd}",
            ),
        );
        return Err(Error::BalanceCapExceeded);
    }
    Ok(())
}

/// What the receipts recorded for this account's checkout, whichever processor owns it; `NotFound`
/// when no processor has such a receipt.
pub(super) async fn stored_status(
    connection: &Connection,
    account: AccountId,
    checkout: CheckoutId,
) -> PortResult<CheckoutView> {
    let unavailable = |_| PortError::Unavailable;
    let query = Processor::KNOWN
        .iter()
        .map(|processor| {
            format!(
                "SELECT amount_cents,status FROM hosted.{} WHERE account_id=$1 AND operation_id=$2",
                processor.table
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    let row = connection
        .client
        .query_opt(
            &query,
            &[&&account.as_bytes()[..], &&checkout.as_bytes()[..]],
        )
        .await
        .map_err(unavailable)?
        .ok_or(PortError::NotFound)?;
    let cents: i32 = row.try_get(0).map_err(unavailable)?;
    let status: String = row.try_get(1).map_err(unavailable)?;
    // What refunds and lost disputes have already taken from the credit, as the ledger holds it.
    let taken: i64 = connection
        .client
        .query_one(
            "SELECT (coalesce(sum(\
                 charged_back_micro_dollars + refunded_micro_dollars\
             ), 0) / 10000)::bigint FROM finance.funding_lot WHERE payment_ref = $1",
            &[&df_commerce::finance_ids::hex(checkout.as_bytes())],
        )
        .await
        .map_err(unavailable)?
        .try_get(0)
        .map_err(unavailable)?;
    Ok(CheckoutView {
        checkout_id: df_commerce::finance_ids::hex(checkout.as_bytes()),
        amount_cents: u32::try_from(cents).map_err(|_| PortError::Unavailable)?,
        taken_back_cents: u32::try_from(taken).unwrap_or(u32::MAX),
        status: match status.as_str() {
            "paid" => CheckoutStatus::Paid,
            "on_hold" => CheckoutStatus::OnHold,
            "failed" => CheckoutStatus::Failed,
            "cancelled" => CheckoutStatus::Cancelled,
            "expired" => CheckoutStatus::Expired,
            _ => CheckoutStatus::Pending,
        },
    })
}

/// The stored receipt for `(account, request)` in `table` (`stripe_checkout` or
/// `paypal_checkout`) as `operation_id, amount_cents, redirect_url, is_test_mode, within_window`,
/// after taking the account's admission lock, which is held until the transaction ends so one
/// account's admissions are serialized across instances.
pub(super) async fn lookup(
    transaction: &tokio_postgres::Transaction<'_>,
    table: &str,
    account: AccountId,
    request: OperationId,
    window: &str,
) -> Result<Option<tokio_postgres::Row>, Error> {
    transaction
        .execute(
            "SELECT pg_advisory_xact_lock(\
             hashtextextended('finance.payer:' || encode($1::bytea, 'hex'), 0))",
            &[&&account.as_bytes()[..]],
        )
        .await
        .map_err(Error::Database)?;
    transaction
        .query_opt(
            &format!(
                "SELECT operation_id,amount_cents,redirect_url,is_test_mode, \
                 created_at > clock_timestamp() - interval '{window}' \
                 FROM hosted.{table} WHERE account_id=$1 AND request_id=$2"
            ),
            &[&&account.as_bytes()[..], &&request.as_bytes()[..]],
        )
        .await
        .map_err(Error::Database)
}

/// Admits one new receipt for `account` against the creation window, counting every processor's
/// claim rows (this request's own excluded) durably. Call after `bind`, inside the same
/// transaction as the insert, so the count, the decision and the receipt cannot be separated.
pub(super) async fn admit(
    transaction: &tokio_postgres::Transaction<'_>,
    account: AccountId,
    request: OperationId,
    limit: &CreationLimit,
) -> Result<(), Error> {
    let window_ms = i64::try_from(limit.window_ms()).unwrap_or(i64::MAX);
    let used: i64 = transaction
        .query_one(
            "SELECT count(*) FROM hosted.checkout_provider WHERE account_id=$1 AND request_id<>$3 \
             AND created_at > clock_timestamp() - ($2::bigint * interval '1 millisecond')",
            &[
                &&account.as_bytes()[..],
                &window_ms,
                &&request.as_bytes()[..],
            ],
        )
        .await
        .map_err(Error::Database)?
        .try_get(0)
        .map_err(Error::Database)?;
    if used >= i64::from(limit.limit()) {
        return Err(Error::AtCapacity);
    }
    Ok(())
}
