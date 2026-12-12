//! Durable PayPal receipts bind server offers, orders and captures to one finance purchase.

use std::sync::{Arc, Mutex};

use df_account_app::wire::CheckoutCreated;
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::{AccountId, CheckoutId, OperationId};

use super::{
    Processor,
    creation_limit::CreationLimit,
    paypal_provider::{Capture, Order, cents, dollars, valid_id},
    processor::OrderGateway,
    provider::Error,
    settlement::{self, Receipt, Recorded},
    stripe::{CreationState, claim_creation, claim_settlement},
};
use crate::{
    database::{DatabaseError, Pool},
    finance::{DisputeStage, Finance},
};

pub(super) struct Paypal {
    pub(super) connection: Pool,
    /// The PayPal Orders v2 calls, behind the owned settlement port.
    pub(super) provider: Arc<dyn OrderGateway>,
    pub(super) creations: Arc<Mutex<CreationState>>,
}

fn pool_error(error: DatabaseError) -> Error {
    match error {
        DatabaseError::Query(cause) => Error::Database(cause),
        DatabaseError::Connect | DatabaseError::Migration { .. } => Error::Unavailable,
    }
}

/// Closes unissued PayPal checkout receipts older than PayPal's 5-hour idempotency window so
/// abandoned pre-issue rows do not permanently occupy the per-account balance cap or block closure.
const CLOSE_EXPIRED_UNISSUED_SQL: &str = "\
    UPDATE hosted.paypal_checkout SET cancelled=true, closed=true \
     WHERE operation_id IN (\
         SELECT operation_id FROM hosted.paypal_checkout \
          WHERE paypal_order_id IS NULL AND is_test_mode=$1 AND NOT paid AND NOT closed \
            AND created_at <= clock_timestamp() - interval '5 hours' \
          ORDER BY created_at LIMIT $2\
     )";

/// Selects unsettled PayPal receipts (any age, rotated by `last_swept_at`) and paid receipts
/// within the 60-day hourly refund-reconciliation window.
const SWEEP_ISSUED_SQL: &str = "\
    SELECT operation_id,paypal_order_id,paid,capture_started_at IS NOT NULL,\
            created_at <= clock_timestamp() - interval '24 hours' \
       FROM hosted.paypal_checkout \
     WHERE paypal_order_id IS NOT NULL AND is_test_mode=$1 AND NOT closed \
       AND capture_marker IS NULL \
       AND (NOT paid \
         OR (paid AND created_at > clock_timestamp() - interval '60 days' \
             AND coalesce(last_swept_at, '-infinity'::timestamptz) \
                 < clock_timestamp() - interval '1 hour')) \
       AND coalesce(capture_started_at, created_at) \
           < clock_timestamp() - interval '1 minute' \
     ORDER BY last_swept_at NULLS FIRST, created_at LIMIT $2";

/// Where an order stands after `complete` asked PayPal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Completion {
    /// The capture is verified and credited (now or earlier).
    Credited,
    /// PayPal has not finished: the order awaits approval, or the capture is pending. The sweep and
    /// the webhooks finish it; nothing is wrong and the customer is not refused.
    Pending,
    /// PayPal voided the order: it can no longer be paid.
    Void,
}

/// A fact the processor reported about a capture, applied to the receipt that owns the capture.
pub(super) enum Fact {
    /// The capture was denied or declined.
    Denied,
    /// Money was returned to the buyer. `refund` is PayPal's refund id.
    Refunded {
        refund: String,
        cents: u64,
        /// When PayPal made the refund.
        time: Option<String>,
    },
    /// A dispute (or a reversal, recorded under its capture) changed stage.
    Dispute {
        dispute: String,
        cents: Option<u64>,
        stage: Recorded,
        /// The provider's own times for it: last change and opening.
        timing: settlement::Timing,
    },
}

impl Fact {
    /// The label this fact is bound to in `hosted.paypal_event`.
    fn kind(&self) -> &'static str {
        match self {
            Self::Denied => "DENIED",
            Self::Refunded { .. } => "REFUNDED",
            Self::Dispute {
                stage: Recorded::Stage(DisputeStage::Open),
                ..
            } => "DISPUTE_OPENED",
            Self::Dispute { .. } => "DISPUTE_CLOSED",
        }
    }
}

impl Paypal {
    pub(super) async fn create(
        &self,
        account: AccountId,
        cents: u32,
        request: OperationId,
        limit: &CreationLimit,
    ) -> PortResult<CheckoutCreated> {
        self.create_receipt(account, cents, request, limit)
            .await
            .map_err(|error| {
                error.audit_for("paypal");
                match error {
                    Error::Mismatch => PortError::Forbidden,
                    Error::Ended => {
                        PortError::Refused(df_account_app::wire::Refusal::CheckoutEnded)
                    }
                    Error::BalanceCapExceeded => {
                        PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)
                    }
                    Error::InProgress => PortError::Busy,
                    Error::AtCapacity => PortError::Throttled,
                    Error::PricesNotApproved => PortError::Forbidden,
                    _ => PortError::UnknownOutcome,
                }
            })
    }

    async fn create_receipt(
        &self,
        account: AccountId,
        cents: u32,
        request: OperationId,
        limit: &CreationLimit,
    ) -> Result<CheckoutCreated, Error> {
        let token = df_customer::SecretToken::generate().map_err(|_| Error::Configuration)?;
        let bytes = df_commerce::finance_ids::unhex(&token.text()).ok_or(Error::Configuration)?;
        let id = bytes.get(..16).ok_or(Error::Configuration)?;
        let amount_cents = i32::try_from(cents).map_err(|_| Error::Mismatch)?;
        let (operation, redirect_url, within_window) = {
            let mut connection = self.connection.acquire().await.map_err(pool_error)?;
            let transaction = connection
                .client
                .transaction()
                .await
                .map_err(Error::Database)?;
            // Admission and receipt insert share one transaction (see Stripe).
            let row = match super::processor::lookup(
                &transaction,
                "paypal_checkout",
                account,
                request,
                "5 hours",
            )
            .await?
            {
                Some(row) => row,
                None => {
                    super::processor::bind(
                        &transaction,
                        account,
                        request,
                        cents,
                        Processor::PAYPAL,
                    )
                    .await?;
                    super::processor::admit(&transaction, account, request, limit).await?;
                    super::processor::require_approved_prices(&transaction).await?;
                    super::processor::require_within_balance_cap(&transaction, account, cents)
                        .await?;
                    transaction
                        .query_one(
                            "INSERT INTO hosted.paypal_checkout(\
                             operation_id,account_id,request_id,amount_cents,currency,is_test_mode\
                             ) VALUES($1,$2,$3,$4,'USD',$5) \
                             RETURNING operation_id,amount_cents,redirect_url,is_test_mode,true",
                            &[
                                &id,
                                &&account.as_bytes()[..],
                                &&request.as_bytes()[..],
                                &amount_cents,
                                &self.provider.is_test_mode(),
                            ],
                        )
                        .await
                        .map_err(Error::Database)?
                }
            };
            transaction.commit().await.map_err(Error::Database)?;
            if row.try_get::<_, i32>(1).map_err(Error::Database)? != amount_cents
                || row.try_get::<_, bool>(3).map_err(Error::Database)?
                    != self.provider.is_test_mode()
            {
                return Err(Error::Mismatch);
            }
            let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            let operation: [u8; 16] = operation.try_into().map_err(|_| Error::Mismatch)?;
            (
                operation,
                row.try_get::<_, Option<String>>(2)
                    .map_err(Error::Database)?,
                row.try_get::<_, bool>(4).map_err(Error::Database)?,
            )
        };
        let operation_hex = df_commerce::finance_ids::hex(&operation);
        if let Some(redirect_url) = redirect_url {
            return Ok(CheckoutCreated {
                checkout_id: operation_hex,
                redirect_url,
            });
        }
        // PayPal's default request-id retention is six hours; an older unknown send needs
        // reconciliation. The customer was never given an approval page for this attempt, so
        // nothing can have been paid: the receipt is closed and the attempt ends, rather than
        // staying unknown. Closing and a result being stored are decided by one conditional
        // statement each, so whichever comes second sees the other: a page stored meanwhile is the
        // answer.
        if !within_window {
            return match self.end_unissued(&operation).await? {
                Some(redirect_url) => Ok(CheckoutCreated {
                    checkout_id: operation_hex,
                    redirect_url,
                }),
                None => Err(Error::Ended),
            };
        }
        let _claim = claim_creation(&self.creations, *account.as_bytes(), operation)?;
        let (order, url) = self.provider.create(&operation_hex, cents).await?;
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        // Stored only while the receipt is still open; one closed meanwhile ends the attempt.
        let row = connection
            .client
            .query_opt(
                "UPDATE hosted.paypal_checkout SET \
                 paypal_order_id=coalesce(paypal_order_id,$2),\
                 redirect_url=coalesce(redirect_url,$3) \
                 WHERE operation_id=$1 AND NOT closed \
                 AND (paypal_order_id IS NULL OR paypal_order_id=$2) RETURNING redirect_url",
                &[&&operation[..], &order, &url],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Ended)?;
        let redirect_url = row.try_get(0).map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.paypal_created",
            format!(
                "SPEND paypal_created operation={operation_hex} order={order} amount_cents={cents}"
            ),
        );
        Ok(CheckoutCreated {
            checkout_id: operation_hex,
            redirect_url,
        })
    }

    /// Asks PayPal where the order stands and settles what it allows. PayPal's reading of the
    /// order decides everything: an approved order is captured however long ago it was approved, a
    /// completed one is verified and credited, one awaiting approval or with a pending capture
    /// stays pending, and a voided one is closed. The capture call itself is idempotent, so every
    /// caller (the webhooks and the sweep) may repeat this safely.
    pub(super) async fn complete(
        &self,
        operation: CheckoutId,
        order_id: &str,
        finance: &Finance,
    ) -> Result<Completion, Error> {
        self.complete_inner(operation, order_id, finance, false)
            .await
    }

    /// Browser-return completion path: skips DB writes and synchronous outbound `inspect` calls
    /// when the receipt is already `paid`, and never stamps `capture_started_at` until PayPal
    /// confirms the order is `APPROVED` or `COMPLETED`.
    pub(super) async fn complete_from_return(
        &self,
        operation: CheckoutId,
        order_id: &str,
        finance: &Finance,
    ) -> Result<Completion, Error> {
        self.complete_inner(operation, order_id, finance, true)
            .await
    }

    async fn complete_inner(
        &self,
        operation: CheckoutId,
        order_id: &str,
        finance: &Finance,
        from_return: bool,
    ) -> Result<Completion, Error> {
        let (account, already_paid, closed, capture_marker) = {
            let connection = self.connection.acquire().await.map_err(pool_error)?;
            let row = connection
                .client
                .query_opt(
                    "SELECT account_id,paid,capture_marker,closed FROM hosted.paypal_checkout \
                     WHERE operation_id=$1 AND paypal_order_id=$2 AND is_test_mode=$3",
                    &[
                        &&operation.as_bytes()[..],
                        &order_id,
                        &self.provider.is_test_mode(),
                    ],
                )
                .await
                .map_err(Error::Database)?
                .ok_or(Error::Mismatch)?;
            let account: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            let account: [u8; 16] = account.try_into().map_err(|_| Error::Mismatch)?;
            (
                account,
                row.try_get::<_, bool>(1).map_err(Error::Database)?,
                row.try_get::<_, bool>(3).map_err(Error::Database)?,
                row.try_get::<_, Option<String>>(2)
                    .map_err(Error::Database)?,
            )
        };
        if already_paid {
            if from_return {
                // Already credited: return immediately from browser return without issuing a DB
                // UPDATE or synchronous outbound PayPal inspect call (webhooks and the hourly
                // sweep handle post-payment refund reconciliation).
                return Ok(Completion::Credited);
            }
            self.reconcile_refunds(finance, order_id).await?;
            return Ok(Completion::Credited);
        }
        if closed {
            return Ok(Completion::Void);
        }
        match capture_marker.as_deref() {
            None => {}
            // The payment was taken back: the checkout is over, which is not a refusal.
            Some("REVERSED") => return Ok(Completion::Void),
            Some(_) => return Err(Error::Mismatch),
        }
        let _claim = claim_settlement(&self.creations, account, *operation.as_bytes())?;
        let operation_hex = df_commerce::finance_ids::hex(operation.as_bytes());
        match self.provider.capture(order_id, &operation_hex).await {
            Ok(_) => {}
            // The processor refused the capture (an order it already captured answers this way, as
            // does one that was never approved): the authoritative order read below decides.
            Err(Error::Rejected) => {}
            Err(error) => {
                // Only stamp `capture_started_at` if PayPal confirms the order is actually
                // APPROVED or COMPLETED, so transient capture failures on approved orders remain
                // sweepable while unapproved visits never stamp `capture_started_at`.
                if let Ok(order) = self.provider.inspect(order_id).await
                    && matches!(order.status.as_str(), "APPROVED" | "COMPLETED")
                    && let Err(stamp_error) = self.mark_capture_started(operation).await
                {
                    df_observe::record_audit_line(
                        "CHECKOUT",
                        format!(
                            "CHECKOUT mark_capture_started_failed operation={operation_hex} \
                             error={stamp_error:?}"
                        ),
                    );
                }
                return Err(error);
            }
        }
        // Inspect also supplies custom_id when the capture response omits purchase-unit details.
        let order = self.provider.inspect(order_id).await?;
        match order.status.as_str() {
            "COMPLETED" => {
                self.mark_capture_started(operation).await?;
            }
            // Awaiting approval: never stamp `capture_started_at` or clear `cancelled` on an
            // unapproved order visit.
            "CREATED" | "PAYER_ACTION_REQUIRED" | "SAVED" | "PENDING_APPROVAL" => {
                return Ok(Completion::Pending);
            }
            "VOIDED" => {
                self.close(operation).await?;
                return Ok(Completion::Void);
            }
            // Approved but not captured yet: stamp `capture_started_at` so the sweep recovers it.
            "APPROVED" => {
                self.mark_capture_started(operation).await?;
                return Ok(Completion::Pending);
            }
            _ => return Err(Error::Mismatch),
        }
        let Some(capture) = verified_capture(&order, order_id, &operation_hex)? else {
            return Ok(Completion::Pending);
        };
        self.credit(
            operation,
            order_id,
            capture,
            &order_refunds(&order)?,
            None,
            finance,
        )
        .await?;
        Ok(Completion::Credited)
    }

    /// Stamps `capture_started_at` and clears any non-closed cancellation only after PayPal
    /// confirms the order is `APPROVED` or `COMPLETED`.
    async fn mark_capture_started(&self, operation: CheckoutId) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET \
                 capture_started_at=coalesce(capture_started_at,clock_timestamp()), \
                 cancelled = cancelled AND closed \
                 WHERE operation_id=$1",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Ends an attempt whose approval page was never stored, in one conditional statement: `None`
    /// when it is now closed, or the page when one was stored first.
    async fn end_unissued(&self, operation: &[u8; 16]) -> Result<Option<String>, Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let closed = connection
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET cancelled=true, closed=true \
                 WHERE operation_id=$1 AND redirect_url IS NULL AND NOT paid",
                &[&&operation[..]],
            )
            .await
            .map_err(Error::Database)?;
        if closed == 1 {
            return Ok(None);
        }
        let stored = connection
            .client
            .query_opt(
                "SELECT redirect_url FROM hosted.paypal_checkout WHERE operation_id=$1",
                &[&&operation[..]],
            )
            .await
            .map_err(Error::Database)?;
        Ok(stored
            .map(|row| row.try_get::<_, Option<String>>(0))
            .transpose()
            .map_err(Error::Database)?
            .flatten())
    }

    /// PayPal says the order can no longer be paid: the receipt is final and leaves the sweep.
    async fn close(&self, operation: CheckoutId) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET cancelled=true, closed=true \
                 WHERE operation_id=$1 AND NOT paid",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Closes an expired unapproved order only while no approval has been seen, so an approval
    /// racing the sweep is never hidden.
    async fn close_unapproved(&self, operation: CheckoutId) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_checkout SET cancelled=true, closed=true \
                 WHERE operation_id=$1 AND NOT paid AND capture_started_at IS NULL",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Reconciles unsettled receipts with PayPal, so a notification that never arrived does not
    /// strand a payment or leave abandoned receipts occupying the balance cap: unissued receipts
    /// past PayPal's 5-hour idempotency window are closed directly; an approved order is captured
    /// however old the approval; an order still awaiting approval is queried at any age and closed
    /// when PayPal reports it voided, missing (404), or still unapproved after 24 hours; and a
    /// paid receipt (for 60 days, hourly) is asked for the refunds PayPal reports on its order.
    /// Each pass takes at most `batch` receipts, least recently tried first, so a backlog drains
    /// in rotation and no receipt is abandoned by age while PayPal can still settle it. `complete`
    /// and the refund facts are idempotent, so repeating any is safe.
    pub(super) async fn sweep(&self, finance: &Finance, batch: usize) -> usize {
        if batch == 0 {
            return 0;
        }
        let limit = i64::try_from(batch).unwrap_or(i64::MAX);
        let closed_unissued = match self.connection.acquire().await {
            Ok(connection) => connection
                .client
                .execute(
                    CLOSE_EXPIRED_UNISSUED_SQL,
                    &[&self.provider.is_test_mode(), &limit],
                )
                .await
                .ok(),
            Err(_) => None,
        };
        let closed_unissued = match closed_unissued {
            Some(count) => usize::try_from(count).unwrap_or(usize::MAX),
            None => {
                df_observe::record_audit_line(
                    "hosted.paypal_sweep_failed",
                    "SPEND paypal_sweep_failed error=close_unissued".to_owned(),
                );
                0
            }
        };
        let rows = match self.connection.acquire().await {
            Ok(connection) => connection
                .client
                .query(SWEEP_ISSUED_SQL, &[&self.provider.is_test_mode(), &limit])
                .await
                .ok(),
            Err(_) => None,
        };
        let Some(rows) = rows else {
            df_observe::record_audit_line(
                "hosted.paypal_sweep_failed",
                "SPEND paypal_sweep_failed error=query".to_owned(),
            );
            return closed_unissued;
        };
        let mut attempted = closed_unissued;
        for row in rows {
            let (Ok(operation), Ok(order), Ok(paid), Ok(approved), Ok(expired)) = (
                row.try_get::<_, Vec<u8>>(0),
                row.try_get::<_, String>(1),
                row.try_get::<_, bool>(2),
                row.try_get::<_, bool>(3),
                row.try_get::<_, bool>(4),
            ) else {
                continue;
            };
            let Ok(operation) = CheckoutId::from_bytes(&operation) else {
                continue;
            };
            attempted += 1;
            // Stamp before trying so a stuck receipt goes to the back of the queue either way.
            let stamped = match self.connection.acquire().await {
                Ok(connection) => connection
                    .client
                    .execute(
                        "UPDATE hosted.paypal_checkout SET last_swept_at=clock_timestamp() \
                         WHERE operation_id=$1",
                        &[&&operation.as_bytes()[..]],
                    )
                    .await
                    .is_ok(),
                Err(_) => false,
            };
            if !stamped {
                continue;
            }
            let outcome = if paid {
                self.reconcile_refunds(finance, &order).await
            } else if approved {
                self.complete(operation, &order, finance).await.map(|_| ())
            } else {
                self.reconcile_unapproved(operation, &order, expired, finance)
                    .await
            };
            if let Err(error) = outcome {
                error.audit_for("paypal");
            }
        }
        attempted
    }

    /// Asks after an order the customer has not been seen to approve: PayPal's answer decides. An
    /// approved or completed order settles through `complete` regardless of age; a voided or
    /// missing (404) order is closed; one still awaiting approval is closed once older than 24
    /// hours so abandoned checkouts release the per-account balance cap.
    async fn reconcile_unapproved(
        &self,
        operation: CheckoutId,
        order_id: &str,
        expired: bool,
        finance: &Finance,
    ) -> Result<(), Error> {
        let order = match self.provider.inspect(order_id).await {
            Ok(order) => order,
            // PayPal returns 404 (`Error::Rejected`) when an abandoned order is purged.
            Err(Error::Rejected) => return self.close(operation).await,
            Err(error) => return Err(error),
        };
        match order.status.as_str() {
            "APPROVED" | "COMPLETED" => self
                .complete(operation, order_id, finance)
                .await
                .map(|_| ()),
            "VOIDED" => self.close(operation).await,
            _ if expired => self.close_unapproved(operation).await,
            _ => Ok(()),
        }
    }

    /// Records every completed refund PayPal reports on a paid receipt's order as a fact of the
    /// receipt, so a refund notification that never arrived still takes the credit back.
    async fn reconcile_refunds(&self, finance: &Finance, order_id: &str) -> Result<(), Error> {
        let order = self.provider.inspect(order_id).await?;
        let unit = order.purchase_units.first().ok_or(Error::Mismatch)?;
        let Some(payments) = unit.payments.as_ref() else {
            return Ok(());
        };
        let Some(capture) = payments.captures.first() else {
            return Ok(());
        };
        for (refund, refunded, time) in order_refunds(&order)? {
            let fact = Fact::Refunded {
                cents: refunded,
                refund: refund.clone(),
                time,
            };
            self.settle_fact(
                finance,
                &format!("sweep-{refund}"),
                &capture.id,
                Some(order_id),
                fact,
            )
            .await?;
        }
        Ok(())
    }

    /// The checkout waiting on `order_id`, for an order-approved notification.
    pub(super) async fn operation_for_order(
        &self,
        order_id: &str,
    ) -> Result<Option<CheckoutId>, Error> {
        if !valid_id(order_id) {
            return Err(Error::Mismatch);
        }
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let row = connection
            .client
            .query_opt(
                "SELECT operation_id FROM hosted.paypal_checkout \
                 WHERE paypal_order_id=$1 AND is_test_mode=$2",
                &[&order_id, &self.provider.is_test_mode()],
            )
            .await
            .map_err(Error::Database)?;
        row.map(|row| {
            let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            CheckoutId::from_bytes(&operation).map_err(|_| Error::Mismatch)
        })
        .transpose()
    }

    /// Marks the checkout cancelled when, and only when, PayPal says its order is still awaiting
    /// approval or was voided. The browser's cancel link proves nothing by itself: the customer may
    /// have approved elsewhere, and an approved or completed order is left to settle. A cancelled
    /// mark never blocks a later capture; a paid receipt stays paid.
    pub(super) async fn cancel(&self, operation: CheckoutId) -> Result<(), Error> {
        let (order, paid, closed, capture_started): (Option<String>, bool, bool, bool) = {
            let connection = self.connection.acquire().await.map_err(pool_error)?;
            let row = connection
                .client
                .query_opt(
                    "SELECT paypal_order_id, paid, closed, capture_started_at IS NOT NULL \
                     FROM hosted.paypal_checkout WHERE operation_id=$1",
                    &[&&operation.as_bytes()[..]],
                )
                .await
                .map_err(Error::Database)?
                .ok_or(Error::Mismatch)?;
            (
                row.try_get(0).map_err(Error::Database)?,
                row.try_get(1).map_err(Error::Database)?,
                row.try_get(2).map_err(Error::Database)?,
                row.try_get(3).map_err(Error::Database)?,
            )
        };
        if paid || closed || capture_started {
            return Ok(());
        }
        let Some(order) = order else {
            return Ok(());
        };
        let order = self.provider.inspect(&order).await?;
        if !self.apply_cancellation(operation, &order.status).await? {
            return Ok(());
        }
        df_observe::record_audit_line(
            "hosted.paypal_cancelled",
            format!(
                "SPEND paypal_cancelled operation={}",
                df_commerce::finance_ids::hex(operation.as_bytes())
            ),
        );
        Ok(())
    }

    /// Claims a `CHECKOUT.ORDER.APPROVED` webhook event in `hosted.paypal_event` before issuing
    /// outbound capture/inspect calls. Returns `Ok(true)` if the caller should proceed, `Ok(false)`
    /// if this exact event was already completed (deduplicated replay), or `Err(Error::Mismatch)`
    /// if the event id is already bound to a different checkout/order/kind.
    pub(super) async fn claim_approved_event(
        &self,
        event: &str,
        operation: CheckoutId,
        order_id: &str,
    ) -> Result<bool, Error> {
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_one(
                "INSERT INTO hosted.paypal_event(event_id,operation_id,capture_id,event_kind) \
                 VALUES($1,$2,$3,'APPROVED') \
                 ON CONFLICT(event_id) DO UPDATE SET event_id=excluded.event_id \
                 RETURNING operation_id,capture_id,event_kind,credited",
                &[&event, &&operation.as_bytes()[..], &order_id],
            )
            .await
            .map_err(Error::Database)?;
        if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
            || row.try_get::<_, String>(1).map_err(Error::Database)? != order_id
            || row.try_get::<_, String>(2).map_err(Error::Database)? != "APPROVED"
        {
            return Err(Error::Mismatch);
        }
        let credited: bool = row.try_get(3).map_err(Error::Database)?;
        transaction.commit().await.map_err(Error::Database)?;
        Ok(!credited)
    }

    /// Marks an already-claimed webhook event row in `hosted.paypal_event` as completed so
    /// subsequent replays are deduplicated without outbound PayPal calls.
    pub(super) async fn mark_event_credited(&self, event: &str) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Checks whether a `PAYMENT.CAPTURE.COMPLETED` event id is already recorded in
    /// `hosted.paypal_event` before issuing outbound `provider.inspect`. Returns `Ok(true)` if
    /// processing should continue, `Ok(false)` if this exact event was already completed, or
    /// `Err(Error::Mismatch)` if the event id belongs to another operation/capture/kind.
    pub(super) async fn check_completed_event(
        &self,
        event: &str,
        operation: CheckoutId,
        capture_id: &str,
    ) -> Result<bool, Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let row = connection
            .client
            .query_opt(
                "SELECT operation_id,capture_id,event_kind,credited \
                 FROM hosted.paypal_event WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        let Some(row) = row else {
            return Ok(true);
        };
        if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
            || row.try_get::<_, String>(1).map_err(Error::Database)? != capture_id
            || row.try_get::<_, String>(2).map_err(Error::Database)? != "COMPLETED"
        {
            return Err(Error::Mismatch);
        }
        let credited: bool = row.try_get(3).map_err(Error::Database)?;
        Ok(!credited)
    }

    /// Writes what PayPal's reading of the order (`status`) allows the cancel link to mean, and
    /// says whether it marked the receipt. A voided order is closed; one awaiting approval is
    /// marked cancelled only while no approval has been seen, so an approval that arrived after
    /// the status was read wins; any other status marks nothing.
    pub(super) async fn apply_cancellation(
        &self,
        operation: CheckoutId,
        status: &str,
    ) -> Result<bool, Error> {
        match status {
            "VOIDED" => {
                self.close(operation).await?;
                Ok(true)
            }
            "CREATED" | "PAYER_ACTION_REQUIRED" | "SAVED" | "PENDING_APPROVAL" => {
                let connection = self.connection.acquire().await.map_err(pool_error)?;
                let marked = connection
                    .client
                    .execute(
                        "UPDATE hosted.paypal_checkout SET cancelled=true \
                         WHERE operation_id=$1 AND NOT paid AND capture_started_at IS NULL",
                        &[&&operation.as_bytes()[..]],
                    )
                    .await
                    .map_err(Error::Database)?;
                Ok(marked == 1)
            }
            _ => Ok(false),
        }
    }

    pub(super) async fn credit(
        &self,
        operation: CheckoutId,
        order_id: &str,
        capture: &Capture,
        refunds: &[(String, u64, Option<String>)],
        event: Option<&str>,
        finance: &Finance,
    ) -> Result<(), Error> {
        if !is_captured(&capture.status) || !valid_id(&capture.id) {
            return Err(Error::Mismatch);
        }
        let reference = df_commerce::finance_ids::hex(operation.as_bytes());
        if capture
            .custom_id
            .as_ref()
            .is_some_and(|id| id != &reference)
        {
            return Err(Error::Mismatch);
        }
        // Serializes receipt settlement; cancellation rolls back this acknowledgement, while
        // Finance repairs its separate durable commit via the canonical processor/operation
        // business key.
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT account_id,amount_cents,currency,is_test_mode,paypal_order_id,capture_id,\
                 paid,capture_marker,closed,on_hold FROM hosted.paypal_checkout \
                 WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let cents: i32 = row.try_get(1).map_err(Error::Database)?;
        let cents = u32::try_from(cents).map_err(|_| Error::Mismatch)?;
        let previous_capture: Option<String> = row.try_get(5).map_err(Error::Database)?;
        let marker: Option<String> = row.try_get(7).map_err(Error::Database)?;
        let closed: bool = row.try_get(8).map_err(Error::Database)?;
        let on_hold: bool = row.try_get(9).map_err(Error::Database)?;
        if capture.amount.value != dollars(cents)
            || capture.amount.currency_code
                != row.try_get::<_, String>(2).map_err(Error::Database)?
            || row.try_get::<_, bool>(3).map_err(Error::Database)? != self.provider.is_test_mode()
            || row
                .try_get::<_, Option<String>>(4)
                .map_err(Error::Database)?
                .as_deref()
                != Some(order_id)
            || previous_capture
                .as_deref()
                .is_some_and(|id| id != capture.id)
            || marker.as_deref() == Some("DENIED")
        {
            return Err(Error::Mismatch);
        }
        if let Some(event) = event {
            bind_event(&transaction, event, operation, &capture.id, "COMPLETED").await?;
        }
        let paid: bool = row.try_get(6).map_err(Error::Database)?;
        if !paid && closed && on_hold {
            if let Some(event) = event {
                transaction
                    .execute(
                        "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                        &[&event],
                    )
                    .await
                    .map_err(Error::Database)?;
            }
            transaction.commit().await.map_err(Error::Database)?;
            return Ok(());
        }
        let updated_capture = transaction
            .execute(
                "UPDATE hosted.paypal_checkout SET capture_id=$2 WHERE operation_id=$1 \
                 AND NOT EXISTS(\
                     SELECT 1 FROM hosted.paypal_checkout \
                     WHERE capture_id=$2 AND operation_id<>$1\
                 )",
                &[&&operation.as_bytes()[..], &capture.id],
            )
            .await
            .map_err(Error::Database)?;
        if updated_capture != 1 {
            return Err(Error::Mismatch);
        }
        let receipt = self.receipt(operation, cents);
        // The refunds PayPal already reports on this very order are facts of the receipt before
        // anything is posted, so a capture that was refunded is never credited in full. They are
        // read on every completion, including a replay for a receipt already paid.
        for (refund, refunded, time) in refunds {
            settlement::record_refund(
                &transaction,
                &receipt,
                refund,
                *refunded,
                false,
                time.as_deref(),
            )
            .await?;
        }
        if paid {
            let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
                Ok(settled) => settled,
                Err(Error::BalanceCapExceeded) => {
                    // Terminal balance-cap collision during replay reconciliation: flag `on_hold`
                    // for operator remediation, mark the webhook event credited so retries stop,
                    // and commit before returning terminal `BalanceCapExceeded` (200 OK).
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout SET on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    if let Some(event) = event {
                        transaction
                            .execute(
                                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                                &[&event],
                            )
                            .await
                            .map_err(Error::Database)?;
                    }
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_replay_reconcile_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_replay_reconcile_balance_cap_exceeded \
                             operation={reference} capture={} cents={cents} \
                             action=operator_review_required",
                            capture.id
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(error) => return Err(error),
            };
            if settled.ledger.found {
                Self::write_flags(
                    &transaction,
                    operation,
                    true,
                    settled.is_taken_back(),
                    settled.is_held,
                )
                .await?;
            }
        }
        if !paid {
            // The posting commits together with every refund and dispute already recorded for
            // this receipt, so the credit is never spendable before they apply.
            let account: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            let facts = settlement::facts(&transaction, &receipt).await?;
            let ledger = match finance
                .paypal_purchase(
                    AccountId::from_bytes(&account).map_err(|_| Error::Mismatch)?,
                    cents,
                    &reference,
                    self.provider.is_test_mode(),
                    &facts,
                )
                .await
            {
                Ok(ledger) => ledger,
                Err(PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)) => {
                    // Terminal balance-cap collision at settlement: keep `paid = false` (no credit
                    // granted), close `replayable` (`closed = true`) and flag `on_hold = true` for
                    // operator refund/remediation, and mark `hosted.paypal_event.credited = true`
                    // so signed replays deduplicate without redundant outbound PayPal API calls.
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout \
                             SET paid = false, closed = true, on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    if let Some(event) = event {
                        transaction
                            .execute(
                                "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                                &[&event],
                            )
                            .await
                            .map_err(Error::Database)?;
                    }
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_settlement_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_settlement_balance_cap_exceeded operation={reference} \
                             capture={} cents={cents} action=operator_review_required",
                            capture.id
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(err) => return Err(Error::Finance(err)),
            };
            let settled = settlement::Settled::of(ledger, &facts);
            if !settled.ledger.found {
                return Err(Error::Finance(PortError::Unavailable));
            }
            Self::write_flags(
                &transaction,
                operation,
                true,
                settled.is_taken_back(),
                settled.is_held,
            )
            .await?;
        }
        if let Some(event) = event {
            transaction
                .execute(
                    "UPDATE hosted.paypal_event SET credited=true WHERE event_id=$1",
                    &[&event],
                )
                .await
                .map_err(Error::Database)?;
        }
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.paypal_credited",
            format!(
                "SPEND paypal_credited operation={reference} capture={} replay={paid}",
                capture.id
            ),
        );
        Ok(())
    }

    /// The receipt of `operation`, for settlement.
    fn receipt(&self, operation: CheckoutId, cents: u32) -> Receipt<'static> {
        Receipt {
            processor: Processor::PAYPAL,
            operation,
            cents,
            keys: if self.provider.is_test_mode() {
                &["paypal_sandbox", "paypal"]
            } else {
                &["paypal"]
            },
        }
    }

    /// Writes the receipt flags settlement decided: `is_credited` before the money was taken back,
    /// `is_taken_back` once nothing is left (a whole refund, reversal or lost dispute), and whether
    /// a dispute holds what remains.
    async fn write_flags(
        transaction: &tokio_postgres::Transaction<'_>,
        operation: CheckoutId,
        is_credited: bool,
        is_taken_back: bool,
        is_held: bool,
    ) -> Result<(), Error> {
        transaction
            .execute(
                "UPDATE hosted.paypal_checkout SET paid = $2 AND NOT $3, \
                 capture_marker = CASE WHEN $3 THEN 'REVERSED' ELSE capture_marker END, \
                 on_hold = $4 AND $2 AND NOT $3 WHERE operation_id=$1",
                &[
                    &&operation.as_bytes()[..],
                    &is_credited,
                    &is_taken_back,
                    &is_held,
                ],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// The checkout that owns `capture`: the receipt that recorded it, else the one whose order
    /// PayPal says the capture belongs to (a refund or dispute can arrive before the receipt has
    /// the capture, and `order_hint` is only used when the event names it). `None` for a capture
    /// of another business on the same PayPal account.
    async fn operation_for_capture(
        &self,
        capture: &str,
        order_hint: Option<&str>,
    ) -> Result<Option<CheckoutId>, Error> {
        if !valid_id(capture) {
            return Err(Error::Mismatch);
        }
        {
            let connection = self.connection.acquire().await.map_err(pool_error)?;
            let known = connection
                .client
                .query_opt(
                    "SELECT operation_id FROM hosted.paypal_checkout \
                     WHERE capture_id=$1 AND is_test_mode=$2",
                    &[&capture, &self.provider.is_test_mode()],
                )
                .await
                .map_err(Error::Database)?;
            if let Some(row) = known {
                let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
                return CheckoutId::from_bytes(&operation)
                    .map(Some)
                    .map_err(|_| Error::Mismatch);
            }
        }
        let order = match order_hint {
            Some(order) => order.to_owned(),
            None => {
                self.provider
                    .lookup_capture(capture)
                    .await?
                    .supplementary_data
                    .ok_or(Error::Mismatch)?
                    .related_ids
                    .order_id
            }
        };
        self.operation_for_order(&order).await
    }

    /// Applies one processor fact about `capture` to its receipt: the fact is recorded under the
    /// receipt's row lock and, if the purchase is credited, the ledger is reconciled to all the
    /// receipt's facts in the same transaction, so the order of events, replays and races between
    /// processes cannot leave the receipt and the ledger apart. A fact that arrives before the
    /// credit waits in its record and is applied before the credit becomes spendable (`credit`).
    pub(super) async fn settle_fact(
        &self,
        finance: &Finance,
        event: &str,
        capture: &str,
        order_hint: Option<&str>,
        fact: Fact,
    ) -> Result<(), Error> {
        let Some(operation) = self.operation_for_capture(capture, order_hint).await? else {
            df_observe::record_audit_line(
                "hosted.paypal_fact_foreign",
                format!("SPEND paypal_fact_foreign kind={}", fact.kind()),
            );
            return Ok(());
        };
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT amount_cents,is_test_mode,paid,capture_id \
                 FROM hosted.paypal_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let cents: i32 = row.try_get(0).map_err(Error::Database)?;
        let cents = u32::try_from(cents).map_err(|_| Error::Mismatch)?;
        let known_capture: Option<String> = row.try_get(3).map_err(Error::Database)?;
        if row.try_get::<_, bool>(1).map_err(Error::Database)? != self.provider.is_test_mode()
            || known_capture
                .as_deref()
                .is_some_and(|known| known != capture)
        {
            return Err(Error::Mismatch);
        }
        bind_event(&transaction, event, operation, capture, fact.kind()).await?;
        let receipt = self.receipt(operation, cents);
        match &fact {
            Fact::Denied => {
                transaction
                    .execute(
                        "UPDATE hosted.paypal_checkout \
                         SET capture_marker=coalesce(capture_marker,'DENIED') \
                         WHERE operation_id=$1",
                        &[&&operation.as_bytes()[..]],
                    )
                    .await
                    .map_err(Error::Database)?;
            }
            Fact::Refunded {
                refund,
                cents,
                time,
            } => {
                settlement::record_refund(
                    &transaction,
                    &receipt,
                    refund,
                    *cents,
                    false,
                    time.as_deref(),
                )
                .await?;
            }
            Fact::Dispute {
                dispute,
                cents: disputed,
                stage,
                timing,
            } => {
                let whole = u64::from(receipt.cents);
                settlement::record_dispute(
                    &transaction,
                    &receipt,
                    dispute,
                    disputed.unwrap_or(whole),
                    *stage,
                    true,
                    timing,
                )
                .await?;
            }
        }
        // The fact is committed on its own before the ledger is touched. Finance commits in its own
        // transaction, so a fact that only existed in this one could be rolled back after the
        // ledger had already acted on it, and the next settlement would undo what it did.
        transaction.commit().await.map_err(Error::Database)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let paid: bool = transaction
            .query_one(
                "SELECT paid FROM hosted.paypal_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .try_get(0)
            .map_err(Error::Database)?;
        if !matches!(fact, Fact::Denied) {
            let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
                Ok(settled) => settled,
                Err(Error::BalanceCapExceeded) => {
                    // Terminal balance-cap collision on dispute reversal/correction: flag `on_hold`
                    // for operator remediation and commit so PayPal stops 503 retry storms.
                    transaction
                        .execute(
                            "UPDATE hosted.paypal_checkout SET on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.paypal_reconcile_balance_cap_exceeded",
                        format!(
                            "SPEND paypal_reconcile_balance_cap_exceeded operation={} \
                             status={} action=operator_review_required",
                            df_commerce::finance_ids::hex(operation.as_bytes()),
                            fact.kind()
                        ),
                    );
                    return Err(Error::BalanceCapExceeded);
                }
                Err(error) => return Err(error),
            };
            if settled.ledger.found {
                // A lot exists whether or not the acknowledgement of its posting ever committed
                // (the posting and the receipt are two commits), so the credit is real and the
                // flags follow the ledger; the fact is applied either way, never left waiting.
                Self::write_flags(
                    &transaction,
                    operation,
                    true,
                    settled.is_taken_back(),
                    settled.is_held,
                )
                .await?;
            } else if paid {
                return Err(Error::Finance(PortError::Unavailable));
            } else if settlement::facts(&transaction, &receipt)
                .await?
                .is_wholly_reversed(receipt.cents)
            {
                // Nothing was credited and nothing now will be: the checkout failed.
                Self::write_flags(&transaction, operation, false, true, false).await?;
            }
        }
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.paypal_marked",
            format!(
                "SPEND paypal_marked operation={} status={}",
                df_commerce::finance_ids::hex(operation.as_bytes()),
                fact.kind()
            ),
        );
        Ok(())
    }
}

/// The completed refunds PayPal reports on the order's purchase unit, as `(id, cents)`. A refund
/// whose amount cannot be read is refused. A capture PayPal says was refunded whose refund list is
/// missing or empty is never read as "no refunds": a fully `REFUNDED` capture counts as refunded
/// in whole, and a `PARTIALLY_REFUNDED` one, whose amount is not stated, is `NotReady` until the
/// refunds can be read (the webhook and the sweep retry), so credit is never posted past it.
pub(super) fn order_refunds(order: &Order) -> Result<Vec<(String, u64, Option<String>)>, Error> {
    let Some(payments) = order
        .purchase_units
        .first()
        .and_then(|unit| unit.payments.as_ref())
    else {
        return Ok(Vec::new());
    };
    let mut refunds = payments
        .refunds
        .iter()
        .filter(|refund| refund.status == "COMPLETED")
        .map(|refund| {
            Ok((
                refund.id.clone(),
                cents(&refund.amount).ok_or(Error::Mismatch)?,
                refund.create_time.clone(),
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if let Some(capture) = payments.captures.first() {
        match capture.status.as_str() {
            // Refunded in whole: whatever the list does not account for is refunded too.
            "REFUNDED" => {
                let whole = cents(&capture.amount).ok_or(Error::Mismatch)?;
                let listed = refunds
                    .iter()
                    .try_fold(0_u64, |sum, (_, refunded, _)| sum.checked_add(*refunded))
                    .ok_or(Error::Mismatch)?;
                if listed < whole {
                    refunds.push((
                        format!("capture-refunded:{}", capture.id),
                        whole - listed,
                        None,
                    ));
                }
            }
            "PARTIALLY_REFUNDED" if refunds.is_empty() => return Err(Error::NotReady),
            _ => {}
        }
    }
    Ok(refunds)
}

/// Whether a capture status means PayPal took the money (before or after any refund).
pub(super) fn is_captured(status: &str) -> bool {
    matches!(status, "COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED")
}

/// The verified capture of a completed order, or `None` while PayPal still reports it pending
/// (an e-check or a review: nothing is wrong, the capture completes later). Anything that does not
/// match the receipt, or a capture that ended without payment, is a mismatch.
pub(super) fn verified_capture<'a>(
    order: &'a Order,
    order_id: &str,
    operation: &str,
) -> Result<Option<&'a Capture>, Error> {
    if order.id != order_id || order.status != "COMPLETED" || order.purchase_units.len() != 1 {
        return Err(Error::Mismatch);
    }
    let unit = order.purchase_units.first().ok_or(Error::Mismatch)?;
    if unit.custom_id != operation {
        return Err(Error::Mismatch);
    }
    let captures = &unit.payments.as_ref().ok_or(Error::Mismatch)?.captures;
    if captures.len() != 1 {
        return Err(Error::Mismatch);
    }
    let capture = captures.first().ok_or(Error::Mismatch)?;
    if unit
        .amount
        .as_ref()
        .is_some_and(|amount| amount != &capture.amount)
    {
        return Err(Error::Mismatch);
    }
    match capture.status.as_str() {
        // A capture already refunded (in part or whole) was paid: the refunds are facts of their
        // own and settle against the credit this posts.
        "COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED" => Ok(Some(capture)),
        "PENDING" => Ok(None),
        _ => Err(Error::Mismatch),
    }
}

async fn bind_event(
    transaction: &tokio_postgres::Transaction<'_>,
    event: &str,
    operation: CheckoutId,
    capture: &str,
    kind: &str,
) -> Result<(), Error> {
    let row = transaction
        .query_one(
            "INSERT INTO hosted.paypal_event(event_id,operation_id,capture_id,event_kind) \
             VALUES($1,$2,$3,$4) ON CONFLICT(event_id) DO UPDATE SET event_id=excluded.event_id \
             RETURNING operation_id,capture_id,event_kind",
            &[&event, &&operation.as_bytes()[..], &capture, &kind],
        )
        .await
        .map_err(Error::Database)?;
    if row.try_get::<_, Vec<u8>>(0).map_err(Error::Database)? != operation.as_bytes()
        || row.try_get::<_, String>(1).map_err(Error::Database)? != capture
        || row.try_get::<_, String>(2).map_err(Error::Database)? != kind
    {
        return Err(Error::Mismatch);
    }
    Ok(())
}

impl super::processor::CheckoutProcessor for Paypal {
    fn which(&self) -> Processor {
        Processor::PAYPAL
    }

    fn is_test_mode(&self) -> bool {
        self.provider.is_test_mode()
    }

    fn connection(&self) -> &Pool {
        &self.connection
    }

    fn create<'a>(
        &'a self,
        account: AccountId,
        amount_cents: u32,
        request: OperationId,
        limit: &'a CreationLimit,
    ) -> super::processor::Boxed<'a, PortResult<CheckoutCreated>> {
        Box::pin(Paypal::create(self, account, amount_cents, request, limit))
    }

    fn sweep<'a>(
        &'a self,
        finance: &'a Finance,
        batch: usize,
    ) -> super::processor::Boxed<'a, usize> {
        Box::pin(Paypal::sweep(self, finance, batch))
    }

    fn routes(&self, checkout: super::Checkout) -> axum::Router {
        super::paypal_webhook::router(checkout)
    }
}

#[cfg(test)]
mod sweep_contract_tests {
    use super::{CLOSE_EXPIRED_UNISSUED_SQL, SWEEP_ISSUED_SQL};

    #[test]
    fn paypal_sweep_sql_closes_unissued_past_five_hours_and_never_abandons_old_unapproved() {
        assert!(CLOSE_EXPIRED_UNISSUED_SQL.contains("paypal_order_id IS NULL"));
        assert!(CLOSE_EXPIRED_UNISSUED_SQL.contains("NOT paid AND NOT closed"));
        assert!(CLOSE_EXPIRED_UNISSUED_SQL.contains("interval '5 hours'"));
        assert!(CLOSE_EXPIRED_UNISSUED_SQL.contains("closed=true"));
        assert!(!SWEEP_ISSUED_SQL.contains("interval '1 day'"));
        assert!(SWEEP_ISSUED_SQL.contains("interval '24 hours'"));
        assert!(
            SWEEP_ISSUED_SQL.contains("ORDER BY last_swept_at NULLS FIRST, created_at LIMIT $2")
        );
    }
}
