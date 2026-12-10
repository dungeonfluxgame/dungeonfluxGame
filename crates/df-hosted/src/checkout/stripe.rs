//! Durable checkout receipts bridge Stripe acknowledgements and idempotent finance posting.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use df_account_app::wire::CheckoutCreated;
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::{AccountId, CheckoutId, OperationId};

use super::{
    Processor,
    creation_limit::CreationLimit,
    processor::SessionGateway,
    provider::Error,
    settlement::{self, Receipt},
    webhook::PaidSession,
};
use crate::{
    database::{DatabaseError, Pool},
    finance::{DisputeStage, Finance},
};

pub(super) struct Stripe {
    pub(super) connection: Pool,
    /// The Checkout Sessions calls and signature check, behind the owned settlement port.
    pub(super) gateway: Arc<dyn SessionGateway>,
    pub(super) creations: Arc<Mutex<CreationState>>,
}

fn pool_error(error: DatabaseError) -> Error {
    match error {
        DatabaseError::Query(cause) => Error::Database(cause),
        DatabaseError::Connect | DatabaseError::Migration { .. } => Error::Unavailable,
    }
}

/// Maximum number of provider calls one account can have in flight.
const MAXIMUM_PENDING_CREATES_PER_ACCOUNT: usize = 2;

/// Expires unissued Stripe checkout receipts older than Stripe's 23-hour idempotency window so
/// abandoned pre-issue rows do not permanently occupy the per-account balance cap or block closure.
const EXPIRE_UNISSUED_SQL: &str = "UPDATE hosted.stripe_checkout SET expired=true \
     WHERE operation_id IN (\
         SELECT operation_id FROM hosted.stripe_checkout \
          WHERE stripe_session_id IS NULL AND is_test_mode=$1 \
            AND NOT paid AND NOT taken_back AND NOT expired \
            AND created_at <= clock_timestamp() - interval '23 hours' \
          ORDER BY created_at LIMIT $2\
     )";

/// Tracks the in-process operation claims and per-account pending provider calls.
#[derive(Default)]
pub(super) struct CreationState {
    operations: HashSet<([u8; 16], [u8; 16])>,
    accounts: HashMap<[u8; 16], usize>,
}

pub(super) struct CreationClaim<'a> {
    creations: &'a Mutex<CreationState>,
    account: [u8; 16],
    operation: [u8; 16],
    /// Whether the claim holds one of the account's provider-call slots.
    is_capped: bool,
}

impl Drop for CreationClaim<'_> {
    fn drop(&mut self) {
        let mut state = self
            .creations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.operations.remove(&(self.account, self.operation));
        if !self.is_capped {
            return;
        }
        if let Some(count) = state.accounts.get_mut(&self.account) {
            *count -= 1;
            if *count == 0 {
                state.accounts.remove(&self.account);
            }
        }
    }
}

impl Stripe {
    pub(super) async fn create(
        &self,
        account: AccountId,
        amount_cents: u32,
        request: OperationId,
        limit: &CreationLimit,
    ) -> PortResult<CheckoutCreated> {
        self.create_receipt(account, amount_cents, request, limit)
            .await
            .map_err(|error| {
                error.audit();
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
        amount_cents: u32,
        request: OperationId,
        limit: &CreationLimit,
    ) -> Result<CheckoutCreated, Error> {
        let token = df_customer::SecretToken::generate().map_err(|_| Error::Configuration)?;
        let id = df_commerce::finance_ids::unhex(&token.text()).ok_or(Error::Configuration)?;
        let id = id.get(..16).ok_or(Error::Configuration)?;
        let cents = i32::try_from(amount_cents).map_err(|_| Error::Mismatch)?;
        let (operation, account_id, request_id, within_idempotency_window, existing_url) = {
            let mut connection = self.connection.acquire().await.map_err(pool_error)?;
            let transaction = connection
                .client
                .transaction()
                .await
                .map_err(Error::Database)?;
            // One receipt per (account, request); a new one is admitted against the account's
            // window in the same transaction as its insert, so quota and receipt commit together.
            let row = match super::processor::lookup(
                &transaction,
                "stripe_checkout",
                account,
                request,
                "23 hours",
            )
            .await?
            {
                Some(row) => row,
                None => {
                    super::processor::bind(
                        &transaction,
                        account,
                        request,
                        amount_cents,
                        Processor::STRIPE,
                    )
                    .await?;
                    super::processor::admit(&transaction, account, request, limit).await?;
                    super::processor::require_approved_prices(&transaction).await?;
                    super::processor::require_within_balance_cap(
                        &transaction,
                        account,
                        amount_cents,
                    )
                    .await?;
                    transaction
                        .query_one(
                            "INSERT INTO hosted.stripe_checkout(\
                             operation_id,account_id,request_id,amount_cents,currency,is_test_mode\
                             ) VALUES($1,$2,$3,$4,'usd',$5) \
                             RETURNING operation_id,amount_cents,redirect_url,is_test_mode,true",
                            &[
                                &id,
                                &&account.as_bytes()[..],
                                &&request.as_bytes()[..],
                                &cents,
                                &self.gateway.is_test_mode(),
                            ],
                        )
                        .await
                        .map_err(Error::Database)?
                }
            };
            transaction.commit().await.map_err(Error::Database)?;
            let original: i32 = row.try_get(1).map_err(Error::Database)?;
            let test_mode: bool = row.try_get(3).map_err(Error::Database)?;
            if original != cents || test_mode != self.gateway.is_test_mode() {
                return Err(Error::Mismatch);
            }
            let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
            let operation: [u8; 16] = operation.try_into().map_err(|_| Error::Mismatch)?;
            let existing_url: Option<String> = row.try_get(2).map_err(Error::Database)?;
            let within_idempotency_window: bool = row.try_get(4).map_err(Error::Database)?;
            (
                operation,
                *account.as_bytes(),
                *request.as_bytes(),
                within_idempotency_window,
                existing_url,
            )
        };
        let operation_hex = df_commerce::finance_ids::hex(&operation);
        if let Some(redirect_url) = existing_url {
            return Ok(CheckoutCreated {
                checkout_id: operation_hex,
                redirect_url,
            });
        }
        // Stripe may prune keys after 24 hours. An uncertain older dispatch requires
        // reconciliation. The customer was never given a page for this attempt, so nothing can
        // have been paid: the receipt is closed (expired) and the attempt ends, rather than staying
        // unknown. Closing and a result being stored are decided by one conditional statement each,
        // so whichever comes second sees the other: a page stored meanwhile is the answer.
        if !within_idempotency_window {
            return match self.end_unissued(&operation).await? {
                Some(redirect_url) => Ok(CheckoutCreated {
                    checkout_id: operation_hex,
                    redirect_url,
                }),
                None => Err(Error::Ended),
            };
        }
        // Same-operation callers receive Busy while one request dispatches.
        // Stripe's idempotency key covers duplicate sends from other processes.
        let _claim = claim_creation(&self.creations, account_id, operation)?;
        let session = self.gateway.create(&operation_hex, amount_cents).await?;
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        // Another instance may have stored the same session first (the processor's idempotency key
        // returns one session to both); the stored address is then the answer.
        connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET stripe_session_id=$2,redirect_url=$3 \
                 WHERE operation_id=$1 AND account_id=$4 AND request_id=$5 AND amount_cents=$6 \
                   AND is_test_mode=$7 AND stripe_session_id IS NULL AND NOT expired",
                &[
                    &&operation[..],
                    &session.id,
                    &session.url,
                    &&account_id[..],
                    &&request_id[..],
                    &cents,
                    &self.gateway.is_test_mode(),
                ],
            )
            .await
            .map_err(Error::Database)?;
        let stored: Option<String> = connection
            .client
            .query_opt(
                "SELECT redirect_url FROM hosted.stripe_checkout \
                 WHERE operation_id=$1 AND stripe_session_id=$2",
                &[&&operation[..], &session.id],
            )
            .await
            .map_err(Error::Database)?
            .map(|row| row.try_get::<_, Option<String>>(0))
            .transpose()
            .map_err(Error::Database)?
            .flatten();
        // The receipt was closed while the session was being made: the page was never stored, and
        // the attempt is over.
        let redirect_url = stored.ok_or(Error::Ended)?;
        df_observe::record_audit_line(
            "hosted.stripe_created",
            format!("SPEND stripe_created operation={operation_hex} amount_cents={amount_cents}"),
        );
        Ok(CheckoutCreated {
            checkout_id: operation_hex,
            redirect_url,
        })
    }

    /// The ledger keys a Stripe payment of this mode may be posted under.
    fn ledger_keys(is_test_mode: bool) -> &'static [&'static str] {
        if is_test_mode {
            &["stripe_test", "stripe"]
        } else {
            &["stripe"]
        }
    }

    /// The checkout behind `intent`: a receipt that carries the intent, else the one Stripe says
    /// created it (a refund or dispute can arrive before the paid event, or for a purchase made
    /// before receipts carried the intent). `None` for a charge this deployment did not take.
    async fn operation_for_intent(&self, intent: &str) -> Result<Option<CheckoutId>, Error> {
        {
            let connection = self.connection.acquire().await.map_err(pool_error)?;
            let linked = connection
                .client
                .query_opt(
                    "SELECT operation_id FROM hosted.stripe_checkout WHERE payment_intent=$1",
                    &[&intent],
                )
                .await
                .map_err(Error::Database)?;
            if let Some(row) = linked {
                let operation: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
                return CheckoutId::from_bytes(&operation)
                    .map(Some)
                    .map_err(|_| Error::Mismatch);
            }
        }
        let Some(found) = self.gateway.session_for_intent(intent).await? else {
            return Ok(None);
        };
        let operation = CheckoutId::from_hex(&found.operation_id).map_err(|_| Error::Mismatch)?;
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let receipt = connection
            .client
            .query_opt(
                "SELECT stripe_session_id FROM hosted.stripe_checkout WHERE operation_id=$1",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        match receipt {
            None => Ok(None),
            Some(row) => {
                let session: Option<String> = row.try_get(0).map_err(Error::Database)?;
                if session.as_deref() == Some(&found.id) {
                    Ok(Some(operation))
                } else {
                    Err(Error::Mismatch)
                }
            }
        }
    }

    /// Applies a refund or dispute event to the purchase behind its payment intent. The event is
    /// recorded as a fact of the receipt and, if the purchase is credited, the ledger is
    /// reconciled to all the receipt's facts, in one transaction that holds the receipt's row lock:
    /// whatever order events arrive in, however often, and from whichever process, the receipt and
    /// the ledger agree. A fact that arrives before the purchase is credited waits in its record
    /// and is applied before that credit becomes spendable (`credit`).
    pub(super) async fn take_back(
        &self,
        finance: &Finance,
        kind: &str,
        object: &serde_json::Value,
    ) -> Result<(), Error> {
        let Some((payment, fact)) = stripe_fact(kind, object)? else {
            return Ok(());
        };
        let intent = match payment {
            PaymentRef::Intent(intent) => intent,
            PaymentRef::Charge(charge) => match self.gateway.intent_for_charge(&charge).await? {
                Some(intent) => intent,
                None => {
                    df_observe::record_audit_line(
                        "hosted.stripe_reversal_foreign",
                        format!("SPEND stripe_reversal_foreign kind={kind}"),
                    );
                    return Ok(());
                }
            },
        };
        let intent = intent.as_str();
        let Some(operation) = self.operation_for_intent(intent).await? else {
            df_observe::record_audit_line(
                "hosted.stripe_reversal_foreign",
                format!("SPEND stripe_reversal_foreign kind={kind}"),
            );
            return Ok(());
        };
        self.apply_facts(finance, operation, intent, &[fact], kind)
            .await
    }

    /// Records `facts` on the receipt behind `intent`, commits them, and only then reconciles the
    /// ledger to every fact of the receipt (see `take_back`).
    async fn apply_facts(
        &self,
        finance: &Finance,
        operation: CheckoutId,
        intent: &str,
        facts: &[StripeFact],
        kind: &str,
    ) -> Result<(), Error> {
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT amount_cents,is_test_mode,paid,payment_intent \
                 FROM hosted.stripe_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let amount: i32 = row.try_get(0).map_err(Error::Database)?;
        let is_test_mode: bool = row.try_get(1).map_err(Error::Database)?;
        let linked: Option<String> = row.try_get(3).map_err(Error::Database)?;
        if is_test_mode != self.gateway.is_test_mode()
            || linked.as_deref().is_some_and(|linked| linked != intent)
        {
            return Err(Error::Mismatch);
        }
        let receipt = Receipt {
            processor: Processor::STRIPE,
            operation,
            cents: u32::try_from(amount).map_err(|_| Error::Mismatch)?,
            keys: Self::ledger_keys(is_test_mode),
        };
        for fact in facts {
            record_stripe_fact(&transaction, &receipt, fact).await?;
        }
        transaction
            .execute(
                "UPDATE hosted.stripe_checkout SET payment_intent=coalesce(payment_intent,$2) \
                 WHERE operation_id=$1",
                &[&&operation.as_bytes()[..], &intent],
            )
            .await
            .map_err(Error::Database)?;
        let _ = drain_pending_reversals(&transaction, &receipt, intent).await?;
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
                "SELECT paid FROM hosted.stripe_checkout WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .try_get(0)
            .map_err(Error::Database)?;
        // Settled whether or not the receipt was acknowledged paid: the posting and the receipt are
        // two commits, so a lot may exist for a receipt still marked unpaid, and a reversal must
        // reach it, never wait for the acknowledgement.
        let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
            Ok(settled) => settled,
            Err(Error::BalanceCapExceeded) => {
                // Terminal balance-cap collision on dispute reversal/correction: flag `on_hold`
                // for operator remediation and acknowledge so Stripe stops retrying 503 forever.
                transaction
                    .execute(
                        "UPDATE hosted.stripe_checkout SET on_hold = true WHERE operation_id=$1",
                        &[&&operation.as_bytes()[..]],
                    )
                    .await
                    .map_err(Error::Database)?;
                transaction.commit().await.map_err(Error::Database)?;
                df_observe::record_audit_line(
                    "hosted.stripe_reconcile_balance_cap_exceeded",
                    format!(
                        "SPEND stripe_reconcile_balance_cap_exceeded operation={} kind={kind} \
                         action=operator_review_required",
                        df_commerce::finance_ids::hex(operation.as_bytes())
                    ),
                );
                return Err(Error::BalanceCapExceeded);
            }
            Err(error) => return Err(error),
        };
        if settled.ledger.found {
            let is_taken_back = settled.is_taken_back();
            transaction
                .execute(
                    "UPDATE hosted.stripe_checkout SET paid = NOT $2, \
                     taken_back = taken_back OR $2, on_hold = $3 AND NOT $2 \
                     WHERE operation_id=$1",
                    &[&&operation.as_bytes()[..], &is_taken_back, &settled.is_held],
                )
                .await
                .map_err(Error::Database)?;
        } else if paid {
            return Err(Error::Finance(PortError::Unavailable));
        }
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.stripe_taken_back",
            format!(
                "SPEND stripe_taken_back operation={} kind={kind}",
                df_commerce::finance_ids::hex(operation.as_bytes())
            ),
        );
        Ok(())
    }

    /// Ends an attempt whose page was never stored, in one conditional statement: `None` when it
    /// is now closed, or the page when one was stored first.
    async fn end_unissued(&self, operation: &[u8; 16]) -> Result<Option<String>, Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        let closed = connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET expired=true \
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
                "SELECT redirect_url FROM hosted.stripe_checkout WHERE operation_id=$1",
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

    /// Drains an earlier build's queued reversals for `intent` into facts, committed on their own.
    async fn drain_committed(&self, operation: CheckoutId, intent: &str) -> Result<(), Error> {
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let Some(row) = transaction
            .query_opt(
                "SELECT amount_cents,is_test_mode FROM hosted.stripe_checkout \
                 WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
        else {
            return Ok(());
        };
        let cents: i32 = row.try_get(0).map_err(Error::Database)?;
        let is_test_mode: bool = row.try_get(1).map_err(Error::Database)?;
        let receipt = Receipt {
            processor: Processor::STRIPE,
            operation,
            cents: u32::try_from(cents).map_err(|_| Error::Mismatch)?,
            keys: Self::ledger_keys(is_test_mode),
        };
        drain_pending_reversals(&transaction, &receipt, intent).await?;
        transaction.commit().await.map_err(Error::Database)
    }

    /// Marks a receipt whose checkout session Stripe expired unpaid. A paid receipt is never
    /// marked.
    pub(super) async fn expire(&self, operation: CheckoutId) -> Result<(), Error> {
        let connection = self.connection.acquire().await.map_err(pool_error)?;
        connection
            .client
            .execute(
                "UPDATE hosted.stripe_checkout SET expired=true WHERE operation_id=$1 AND NOT paid",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        Ok(())
    }

    /// Reconciles unsettled receipts with Stripe, so a notification that never arrived does not
    /// strand a payment or leave abandoned unissued rows occupying the balance cap: unissued
    /// receipts past Stripe's 23-hour idempotency window are marked expired; each issued session
    /// not yet paid or expired (created within three days) is read back, and a paid one is
    /// credited exactly as its completed event would, an expired one is marked. Each pass takes
    /// at most `batch` unpaid and `batch` paid receipts, least recently asked first.
    pub(super) async fn sweep(&self, finance: &Finance, batch: usize) -> usize {
        if batch == 0 {
            return 0;
        }
        let limit = i64::try_from(batch).unwrap_or(i64::MAX);
        let expired_unissued = match self.connection.acquire().await {
            Ok(connection) => connection
                .client
                .execute(EXPIRE_UNISSUED_SQL, &[&self.gateway.is_test_mode(), &limit])
                .await
                .ok(),
            Err(_) => None,
        };
        let expired_unissued = match expired_unissued {
            Some(count) => usize::try_from(count).unwrap_or(usize::MAX),
            None => {
                df_observe::record_audit_line(
                    "hosted.stripe_sweep_failed",
                    "SPEND stripe_sweep_failed error=expire_unissued".to_owned(),
                );
                0
            }
        };
        let rows = match self.connection.acquire().await {
            Ok(connection) => connection
                .client
                .query(
                    "SELECT operation_id,stripe_session_id FROM hosted.stripe_checkout \
                     WHERE NOT paid AND NOT taken_back AND NOT expired AND is_test_mode=$1 \
                       AND stripe_session_id IS NOT NULL \
                       AND created_at > clock_timestamp() - interval '3 days' \
                       AND created_at < clock_timestamp() - interval '2 minutes' \
                     ORDER BY last_swept_at NULLS FIRST, created_at LIMIT $2",
                    &[&self.gateway.is_test_mode(), &limit],
                )
                .await
                .ok(),
            Err(_) => None,
        };
        let Some(rows) = rows else {
            df_observe::record_audit_line(
                "hosted.stripe_sweep_failed",
                "SPEND stripe_sweep_failed error=query".to_owned(),
            );
            return expired_unissued;
        };
        let mut attempted = expired_unissued;
        for row in rows {
            let (Ok(operation), Ok(session)) =
                (row.try_get::<_, Vec<u8>>(0), row.try_get::<_, String>(1))
            else {
                continue;
            };
            let Ok(operation) = CheckoutId::from_bytes(&operation) else {
                continue;
            };
            attempted += 1;
            let stamped = match self.connection.acquire().await {
                Ok(connection) => connection
                    .client
                    .execute(
                        "UPDATE hosted.stripe_checkout SET last_swept_at=clock_timestamp() \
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
            let outcome = match self.gateway.retrieve(&session).await {
                Ok(state) if state.payment_status == "paid" => {
                    // What became of the payment is read first: a payment already refunded or
                    // disputed is never credited as if nothing had happened to it.
                    let intent = state.session.payment_intent.clone();
                    let read = match &intent {
                        Some(intent) => self.refresh(finance, operation, intent).await,
                        None => Ok(()),
                    };
                    match read {
                        Ok(()) => {
                            let event = format!("sweep:{session}");
                            self.credit(&event, state.session, finance).await
                        }
                        Err(error) => Err(error),
                    }
                }
                Ok(state) if state.status == "expired" => self.expire(operation).await,
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = outcome {
                error.audit();
            }
        }
        // Paid receipts have their own batch: unpaid sessions (abandoned pages included) are asked
        // after on every pass and must never crowd out the reading of a missed refund or dispute.
        attempted + self.sweep_paid(finance, batch).await
    }

    /// Asks Stripe what became of paid receipts (for 60 days, each at most hourly): the refunded
    /// total of the charge and every dispute with its stage are recorded as facts, so a refund or
    /// dispute notification that never arrived still reaches the ledger.
    async fn sweep_paid(&self, finance: &Finance, batch: usize) -> usize {
        if batch == 0 {
            return 0;
        }
        let limit = i64::try_from(batch).unwrap_or(i64::MAX);
        let rows = match self.connection.acquire().await {
            Ok(connection) => connection
                .client
                .query(
                    "SELECT operation_id,payment_intent FROM hosted.stripe_checkout \
                     WHERE paid AND payment_intent IS NOT NULL AND is_test_mode=$1 \
                       AND (created_at > clock_timestamp() - interval '60 days' OR on_hold) \
                       AND coalesce(last_swept_at, '-infinity'::timestamptz) \
                           < clock_timestamp() - interval '1 hour' \
                     ORDER BY last_swept_at NULLS FIRST, created_at LIMIT $2",
                    &[&self.gateway.is_test_mode(), &limit],
                )
                .await
                .ok(),
            Err(_) => None,
        };
        let Some(rows) = rows else {
            return 0;
        };
        let mut attempted = 0;
        for row in rows {
            let (Ok(operation), Ok(intent)) =
                (row.try_get::<_, Vec<u8>>(0), row.try_get::<_, String>(1))
            else {
                continue;
            };
            let Ok(operation) = CheckoutId::from_bytes(&operation) else {
                continue;
            };
            attempted += 1;
            let stamped = match self.connection.acquire().await {
                Ok(connection) => connection
                    .client
                    .execute(
                        "UPDATE hosted.stripe_checkout SET last_swept_at=clock_timestamp() \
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
            let outcome = self.refresh(finance, operation, &intent).await;
            if let Err(error) = outcome {
                error.audit();
            }
        }
        attempted
    }

    /// Asks Stripe what became of the payment behind `intent` and records what it says (the
    /// charge's present refunded total, zero included, and every dispute with its stage) as facts
    /// of the receipt, then settles the ledger to them.
    pub(super) async fn refresh(
        &self,
        finance: &Finance,
        operation: CheckoutId,
        intent: &str,
    ) -> Result<(), Error> {
        let seen = self.gateway.intent_state(intent).await?;
        let mut facts = Vec::new();
        if let Some((charge, refunded)) = seen.refunded {
            facts.push(StripeFact::Refund {
                id: charge,
                cents: refunded,
                current: true,
            });
        }
        for dispute in seen.disputes {
            facts.push(StripeFact::Dispute {
                id: dispute.id,
                cents: dispute.amount,
                stage: match dispute.status.as_str() {
                    "lost" => DisputeStage::Lost,
                    "won" | "warning_closed" | "charge_refunded" | "prevented" => {
                        DisputeStage::Released
                    }
                    _ => DisputeStage::Open,
                },
            });
        }
        if facts.is_empty() {
            return Ok(());
        }
        self.apply_facts(finance, operation, intent, &facts, "polled")
            .await
    }

    /// A refund's lifecycle event (it failed, was canceled, or changed): the refund object names
    /// its payment, and Stripe's present reading of that payment replaces what was recorded.
    pub(super) async fn refresh_from_refund(
        &self,
        finance: &Finance,
        object: &serde_json::Value,
    ) -> Result<(), Error> {
        let intent = match object.get("payment_intent") {
            Some(serde_json::Value::String(intent)) => Some(intent.clone()),
            Some(serde_json::Value::Object(expanded)) => expanded
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            _ => None,
        };
        let intent = match (
            intent,
            object.get("charge").and_then(serde_json::Value::as_str),
        ) {
            (Some(intent), _) => intent,
            (None, Some(charge)) => match self.gateway.intent_for_charge(charge).await? {
                Some(intent) => intent,
                None => return Ok(()),
            },
            // A refund that names neither its intent nor its charge cannot be tied to a payment:
            // refused, so Stripe retries it and it is seen, never acknowledged unread.
            (None, None) => return Err(Error::Mismatch),
        };
        let Some(operation) = self.operation_for_intent(&intent).await? else {
            return Ok(());
        };
        self.refresh(finance, operation, &intent).await
    }

    pub(super) async fn credit(
        &self,
        event: &str,
        session: PaidSession,
        finance: &Finance,
    ) -> Result<(), Error> {
        let operation =
            CheckoutId::from_hex(&session.metadata.operation_id).map_err(|_| Error::Mismatch)?;
        let reference = df_commerce::finance_ids::hex(operation.as_bytes());
        if let Some(intent) = session.payment_intent.as_deref() {
            // What an earlier build queued for this payment becomes committed facts before
            // Finance acts, so a failed commit afterwards cannot lose a fact the ledger used.
            self.drain_committed(operation, intent).await?;
        }
        let mut connection = self.connection.acquire().await.map_err(pool_error)?;
        let transaction = connection
            .client
            .transaction()
            .await
            .map_err(Error::Database)?;
        let row = transaction
            .query_opt(
                "SELECT account_id,amount_cents,currency,is_test_mode,stripe_session_id,paid,\
                 taken_back,payment_intent,on_hold,expired FROM hosted.stripe_checkout \
                 WHERE operation_id=$1 FOR UPDATE",
                &[&&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?
            .ok_or(Error::Mismatch)?;
        let account: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
        let cents: i32 = row.try_get(1).map_err(Error::Database)?;
        let currency: String = row.try_get(2).map_err(Error::Database)?;
        let is_test_mode: bool = row.try_get(3).map_err(Error::Database)?;
        let stripe_session: Option<String> = row.try_get(4).map_err(Error::Database)?;
        let paid: bool = row.try_get(5).map_err(Error::Database)?;
        let linked: Option<String> = row.try_get(7).map_err(Error::Database)?;
        let on_hold: bool = row.try_get(8).map_err(Error::Database)?;
        let expired: bool = row.try_get(9).map_err(Error::Database)?;
        if row.try_get::<_, bool>(6).map_err(Error::Database)? || (!paid && on_hold && expired) {
            return Ok(());
        }
        if session.amount_total != i64::from(cents)
            || session.currency != currency
            || session.livemode == is_test_mode
            || is_test_mode != self.gateway.is_test_mode()
            || session.mode != "payment"
            || stripe_session.as_deref() != Some(&session.id)
            || linked
                .as_deref()
                .zip(session.payment_intent.as_deref())
                .is_some_and(|(linked, intent)| linked != intent)
        {
            return Err(Error::Mismatch);
        }
        let event_row = transaction
            .query_one(
                "INSERT INTO hosted.stripe_event(event_id,operation_id) VALUES($1,$2) \
                 ON CONFLICT(event_id) DO UPDATE SET event_id=excluded.event_id \
                 RETURNING operation_id",
                &[&event, &&operation.as_bytes()[..]],
            )
            .await
            .map_err(Error::Database)?;
        let event_operation: Vec<u8> = event_row.try_get(0).map_err(Error::Database)?;
        if event_operation != operation.as_bytes() {
            return Err(Error::Mismatch);
        }
        transaction
            .execute(
                "UPDATE hosted.stripe_checkout SET payment_intent=coalesce(payment_intent,$2) \
                 WHERE operation_id=$1",
                &[&&operation.as_bytes()[..], &session.payment_intent],
            )
            .await
            .map_err(Error::Database)?;
        if !paid {
            let receipt = Receipt {
                processor: Processor::STRIPE,
                operation,
                cents: u32::try_from(cents).map_err(|_| Error::Mismatch)?,
                keys: Self::ledger_keys(is_test_mode),
            };
            if let Some(intent) = session.payment_intent.as_deref().or(linked.as_deref()) {
                let _ = drain_pending_reversals(&transaction, &receipt, intent).await?;
            }
            // The posting commits together with every refund and dispute already recorded for
            // this receipt, so the credit is never spendable before they apply.
            let account = AccountId::from_bytes(&account).map_err(|_| Error::Mismatch)?;
            let facts = settlement::facts(&transaction, &receipt).await?;
            let ledger = match finance
                .stripe_purchase(
                    account,
                    u32::try_from(cents).map_err(|_| Error::Mismatch)?,
                    &reference,
                    is_test_mode,
                    &facts,
                )
                .await
            {
                Ok(ledger) => ledger,
                Err(PortError::Refused(df_account_app::wire::Refusal::AmountOutOfRange)) => {
                    // Terminal balance-cap collision at settlement: keep `paid = false` (no credit
                    // granted), close `replayable` (`expired = true`) and flag `on_hold = true`
                    // for operator refund/remediation, and commit `hosted.stripe_event` so Stripe
                    // does not enter an infinite 503 retry storm.
                    transaction
                        .execute(
                            "UPDATE hosted.stripe_checkout \
                             SET paid = false, expired = true, on_hold = true \
                             WHERE operation_id=$1",
                            &[&&operation.as_bytes()[..]],
                        )
                        .await
                        .map_err(Error::Database)?;
                    transaction.commit().await.map_err(Error::Database)?;
                    df_observe::record_audit_line(
                        "hosted.stripe_settlement_balance_cap_exceeded",
                        format!(
                            "SPEND stripe_settlement_balance_cap_exceeded operation={reference} \
                             event={event} cents={cents} action=operator_review_required"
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
            let is_taken_back = settled.is_taken_back();
            transaction
                .execute(
                    "UPDATE hosted.stripe_checkout \
                     SET paid = NOT $2, taken_back = $2, on_hold = $3 AND NOT $2 \
                     WHERE operation_id=$1",
                    &[&&operation.as_bytes()[..], &is_taken_back, &settled.is_held],
                )
                .await
                .map_err(Error::Database)?;
        } else if let Some(intent) = session.payment_intent.as_deref().or(linked.as_deref()) {
            // A replay of the completion for a receipt already paid still drains what an earlier
            // build queued for it, and settles it.
            let receipt = Receipt {
                processor: Processor::STRIPE,
                operation,
                cents: u32::try_from(cents).map_err(|_| Error::Mismatch)?,
                keys: Self::ledger_keys(is_test_mode),
            };
            if drain_pending_reversals(&transaction, &receipt, intent).await? > 0 {
                let settled = match settlement::reconcile(&transaction, finance, &receipt).await {
                    Ok(settled) => settled,
                    Err(Error::BalanceCapExceeded) => {
                        // Terminal balance-cap collision during replay reconciliation: flag
                        // `on_hold` for operator remediation, mark the webhook event credited so
                        // retries stop, and commit before returning `BalanceCapExceeded` (200 OK).
                        transaction
                            .execute(
                                "UPDATE hosted.stripe_checkout SET on_hold = true \
                                 WHERE operation_id=$1",
                                &[&&operation.as_bytes()[..]],
                            )
                            .await
                            .map_err(Error::Database)?;
                        transaction
                            .execute(
                                "UPDATE hosted.stripe_event SET credited=true WHERE event_id=$1",
                                &[&event],
                            )
                            .await
                            .map_err(Error::Database)?;
                        transaction.commit().await.map_err(Error::Database)?;
                        df_observe::record_audit_line(
                            "hosted.stripe_replay_reconcile_balance_cap_exceeded",
                            format!(
                                "SPEND stripe_replay_reconcile_balance_cap_exceeded \
                                 operation={reference} event={event} cents={cents} \
                                 action=operator_review_required"
                            ),
                        );
                        return Err(Error::BalanceCapExceeded);
                    }
                    Err(error) => return Err(error),
                };
                if settled.ledger.found {
                    transaction
                        .execute(
                            "UPDATE hosted.stripe_checkout \
                             SET paid = NOT $2, taken_back = taken_back OR $2, \
                             on_hold = $3 AND NOT $2 WHERE operation_id=$1",
                            &[
                                &&operation.as_bytes()[..],
                                &settled.is_taken_back(),
                                &settled.is_held,
                            ],
                        )
                        .await
                        .map_err(Error::Database)?;
                }
            }
        }
        transaction
            .execute(
                "UPDATE hosted.stripe_event SET credited=true WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        transaction.commit().await.map_err(Error::Database)?;
        df_observe::record_audit_line(
            "hosted.stripe_credited",
            format!("SPEND stripe_credited operation={reference} replay={paid}"),
        );
        Ok(())
    }
}

/// One refund or dispute of a Stripe charge, as its event reports it.
enum StripeFact {
    Dispute {
        id: String,
        cents: u64,
        stage: DisputeStage,
    },
    /// The charge's cumulative refunded total. `current` says it is Stripe's own present reading
    /// (a poll), which may be lower than an earlier total because a refund failed or was
    /// canceled; an event's total only ever raises it, since events arrive out of order.
    Refund {
        id: String,
        cents: u64,
        current: bool,
    },
}

/// How an event names the payment it concerns.
enum PaymentRef {
    Intent(String),
    /// The charge a dispute was raised on, when the dispute carries no intent.
    Charge(String),
}

/// The payment intent and fact a refund or dispute event reports. `None` for an event that
/// changes nothing (no intent, or a dispute status that is not an end).
fn stripe_fact(
    kind: &str,
    object: &serde_json::Value,
) -> Result<Option<(PaymentRef, StripeFact)>, Error> {
    let text = |name: &str| object.get(name).and_then(serde_json::Value::as_str);
    // An amount the event does not carry is refused, never read as zero.
    let cents = |name: &str| -> Result<u64, Error> {
        object
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .ok_or(Error::Mismatch)
    };
    // The payment is named by its intent: a string, an expanded object, or (a dispute whose
    // intent is null) the charge it was raised on, which Stripe is asked about.
    let payment = match object.get("payment_intent") {
        Some(serde_json::Value::String(intent)) => PaymentRef::Intent(intent.clone()),
        Some(serde_json::Value::Object(expanded)) => PaymentRef::Intent(
            expanded
                .get("id")
                .and_then(serde_json::Value::as_str)
                .ok_or(Error::Mismatch)?
                .to_owned(),
        ),
        _ => match object.get("charge").and_then(serde_json::Value::as_str) {
            Some(charge) if kind != "refunded" => PaymentRef::Charge(charge.to_owned()),
            _ => return Ok(None),
        },
    };
    let id = text("id")
        .filter(|id| !id.is_empty() && id.len() <= 255)
        .ok_or(Error::Mismatch)?
        .to_owned();
    let fact = match kind {
        "dispute_created" => StripeFact::Dispute {
            id,
            cents: cents("amount")?,
            stage: DisputeStage::Open,
        },
        "dispute_closed" => StripeFact::Dispute {
            id,
            cents: cents("amount")?,
            stage: match text("status") {
                Some("lost") => DisputeStage::Lost,
                Some("won" | "warning_closed" | "charge_refunded" | "prevented") => {
                    DisputeStage::Released
                }
                // A status that is not an end leaves the dispute as it was.
                _ => return Ok(None),
            },
        },
        "refunded" => StripeFact::Refund {
            id,
            cents: cents("amount_refunded")?,
            current: false,
        },
        _ => return Ok(None),
    };
    Ok(Some((payment, fact)))
}

async fn record_stripe_fact(
    transaction: &tokio_postgres::Transaction<'_>,
    receipt: &Receipt<'_>,
    fact: &StripeFact,
) -> Result<(), Error> {
    match fact {
        StripeFact::Dispute { id, cents, stage } => {
            settlement::record_dispute(
                transaction,
                receipt,
                id,
                *cents,
                settlement::Recorded::Stage(*stage),
                false,
                &settlement::Timing::default(),
            )
            .await
        }
        StripeFact::Refund { id, cents, current } => {
            settlement::record_refund(transaction, receipt, id, *cents, *current, None).await
        }
    }
}

/// Applies the refunds and disputes an earlier build kept for `intent` before its purchase was
/// linked (`hosted.stripe_reversal`): each becomes a fact of the receipt and is marked applied.
/// New events never wait there; this only drains what a deployment already held.
async fn drain_pending_reversals(
    transaction: &tokio_postgres::Transaction<'_>,
    receipt: &Receipt<'_>,
    intent: &str,
) -> Result<usize, Error> {
    let rows = transaction
        .query(
            "SELECT event_id,kind,object FROM hosted.stripe_reversal \
             WHERE payment_intent=$1 AND NOT applied ORDER BY received_at",
            &[&intent],
        )
        .await
        .map_err(Error::Database)?;
    let mut drained = 0;
    for row in rows {
        let event: String = row.try_get(0).map_err(Error::Database)?;
        let kind: String = row.try_get(1).map_err(Error::Database)?;
        let object: String = row.try_get(2).map_err(Error::Database)?;
        let object: serde_json::Value =
            serde_json::from_str(&object).map_err(|_| Error::Mismatch)?;
        if let Some((_, fact)) = stripe_fact(&kind, &object)? {
            record_stripe_fact(transaction, receipt, &fact).await?;
        }
        transaction
            .execute(
                "UPDATE hosted.stripe_reversal SET applied=true WHERE event_id=$1",
                &[&event],
            )
            .await
            .map_err(Error::Database)?;
        drained += 1;
    }
    Ok(drained)
}

pub(super) fn claim_creation(
    creations: &Mutex<CreationState>,
    account: [u8; 16],
    operation: [u8; 16],
) -> Result<CreationClaim<'_>, Error> {
    let mut state = creations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.operations.contains(&(account, operation)) {
        return Err(Error::InProgress);
    }
    let count = state.accounts.get(&account).copied().unwrap_or_default();
    if count >= MAXIMUM_PENDING_CREATES_PER_ACCOUNT {
        return Err(Error::AtCapacity);
    }
    state.operations.insert((account, operation));
    state.accounts.insert(account, count + 1);
    Ok(CreationClaim {
        creations,
        account,
        operation,
        is_capped: true,
    })
}

/// Claims one operation's settlement or capture so it runs once at a time, without taking one of
/// the account's creation slots: an approved order must always be able to finish.
pub(super) fn claim_settlement(
    creations: &Mutex<CreationState>,
    account: [u8; 16],
    operation: [u8; 16],
) -> Result<CreationClaim<'_>, Error> {
    let mut state = creations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !state.operations.insert((account, operation)) {
        return Err(Error::InProgress);
    }
    Ok(CreationClaim {
        creations,
        account,
        operation,
        is_capped: false,
    })
}

impl super::processor::CheckoutProcessor for Stripe {
    fn which(&self) -> Processor {
        Processor::STRIPE
    }

    fn is_test_mode(&self) -> bool {
        self.gateway.is_test_mode()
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
        Box::pin(Stripe::create(self, account, amount_cents, request, limit))
    }

    fn sweep<'a>(
        &'a self,
        finance: &'a Finance,
        batch: usize,
    ) -> super::processor::Boxed<'a, usize> {
        Box::pin(Stripe::sweep(self, finance, batch))
    }

    fn routes(&self, checkout: super::Checkout) -> axum::Router {
        super::webhook::router(checkout)
    }
}

#[cfg(test)]
mod sweep_contract_tests {
    use super::EXPIRE_UNISSUED_SQL;

    #[test]
    fn stripe_sweep_sql_expires_unissued_receipts_past_twenty_three_hours() {
        assert!(EXPIRE_UNISSUED_SQL.contains("SET expired=true"));
        assert!(EXPIRE_UNISSUED_SQL.contains("stripe_session_id IS NULL"));
        assert!(EXPIRE_UNISSUED_SQL.contains("NOT paid AND NOT taken_back AND NOT expired"));
        assert!(EXPIRE_UNISSUED_SQL.contains("interval '23 hours'"));
    }
}
