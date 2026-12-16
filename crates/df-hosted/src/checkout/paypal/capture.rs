//! PayPal checkout creation, capture completion, and receipt closure.

use df_account_app::wire::CheckoutCreated;
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::{AccountId, CheckoutId, OperationId};

use super::{Completion, Paypal, order_refunds, pool_error, verified_capture};
use crate::{
    checkout::{
        Processor,
        creation_limit::CreationLimit,
        processor,
        provider::Error,
        stripe::{claim_creation, claim_settlement},
    },
    finance::Finance,
};

impl Paypal {
    pub(in crate::checkout) async fn create(
        &self,
        account: AccountId,
        cents: u32,
        request: OperationId,
        limit: &CreationLimit,
    ) -> PortResult<CheckoutCreated> {
        self.create_receipt(account, cents, request, limit)
            .await
            .map_err(|error| {
                error.audit_processor(Processor::PAYPAL);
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
            let row = match processor::lookup(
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
                    processor::bind(&transaction, account, request, cents, Processor::PAYPAL)
                        .await?;
                    processor::admit(&transaction, account, request, limit).await?;
                    processor::require_approved_prices(&transaction).await?;
                    processor::require_within_balance_cap(&transaction, account, cents).await?;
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
    pub(in crate::checkout) async fn complete(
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
    pub(in crate::checkout) async fn complete_from_return(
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
                {
                    let _ = self.mark_capture_started(operation).await;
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
    pub(super) async fn close(&self, operation: CheckoutId) -> Result<(), Error> {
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
    pub(super) async fn close_unapproved(&self, operation: CheckoutId) -> Result<(), Error> {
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
}
