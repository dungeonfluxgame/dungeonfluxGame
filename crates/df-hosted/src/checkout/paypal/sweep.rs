//! PayPal background sweep, unapproved/refund reconciliation, and cancellation.

use df_types::CheckoutId;

use super::{Fact, Paypal, order_refunds, pool_error};
use crate::{
    checkout::{Processor, paypal_provider::valid_id, provider::Error},
    finance::Finance,
};

/// Closes unissued PayPal checkout receipts older than PayPal's 5-hour idempotency window so
/// abandoned pre-issue rows do not permanently occupy the per-account balance cap or block closure.
pub(super) const CLOSE_EXPIRED_UNISSUED_SQL: &str = "\
    UPDATE hosted.paypal_checkout SET cancelled=true, closed=true \
     WHERE operation_id IN (\
         SELECT operation_id FROM hosted.paypal_checkout \
          WHERE paypal_order_id IS NULL AND is_test_mode=$1 AND NOT paid AND NOT closed \
            AND created_at <= clock_timestamp() - interval '5 hours' \
          ORDER BY created_at LIMIT $2\
     )";

/// Selects unsettled PayPal receipts (any age, rotated by `last_swept_at`) and paid receipts
/// within the 60-day hourly refund-reconciliation window.
pub(super) const SWEEP_ISSUED_SQL: &str = "\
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

impl Paypal {
    /// Reconciles unsettled receipts with PayPal, so a notification that never arrived does not
    /// strand a payment or leave abandoned receipts occupying the balance cap: unissued receipts
    /// past PayPal's 5-hour idempotency window are closed directly; an approved order is captured
    /// however old the approval; an order still awaiting approval is queried at any age and closed
    /// when PayPal reports it voided, missing (404), or still unapproved after 24 hours; and a
    /// paid receipt (for 60 days, hourly) is asked for the refunds PayPal reports on its order.
    /// Each pass takes at most `batch` receipts, least recently tried first, so a backlog drains
    /// in rotation and no receipt is abandoned by age while PayPal can still settle it. `complete`
    /// and the refund facts are idempotent, so repeating any is safe.
    pub(in crate::checkout) async fn sweep(&self, finance: &Finance, batch: usize) -> usize {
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
                error.audit_processor(Processor::PAYPAL);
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
    pub(super) async fn reconcile_refunds(
        &self,
        finance: &Finance,
        order_id: &str,
    ) -> Result<(), Error> {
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
    pub(in crate::checkout) async fn operation_for_order(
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
    pub(in crate::checkout) async fn cancel(&self, operation: CheckoutId) -> Result<(), Error> {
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

    /// Writes what PayPal's reading of the order (`status`) allows the cancel link to mean, and
    /// says whether it marked the receipt. A voided order is closed; one awaiting approval is
    /// marked cancelled only while no approval has been seen, so an approval that arrived after
    /// the status was read wins; any other status marks nothing.
    pub(in crate::checkout) async fn apply_cancellation(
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
}
