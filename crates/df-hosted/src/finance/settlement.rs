//! Payment posting and ledger reconciliation for development, Stripe, and PayPal receipts.

use df_commerce::{finance_ids::PayerId, ledger::CurrencyTag};
use df_customer::AccountStore;
use df_finance::settlement::{DisputeFact, RefundFact};
use df_portal::app_api::ports::{PortError, PortResult};
use df_types::AccountId;

use super::{Finance, PENDING_CHECKOUTS_MICRO_USD_SQL, port::finance_error};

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

impl Finance {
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
