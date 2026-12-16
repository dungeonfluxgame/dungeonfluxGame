//! Durable PayPal receipts bind server offers, orders and captures to one finance purchase.

use std::sync::{Arc, Mutex};

use df_account_app::wire::CheckoutCreated;
use df_portal::app_api::ports::PortResult;
use df_types::{AccountId, OperationId};

use super::{
    Processor,
    creation_limit::CreationLimit,
    processor::OrderGateway,
    provider::Error,
    settlement::{Recorded, Timing},
    stripe::CreationState,
};
use crate::{
    database::{DatabaseError, Pool},
    finance::{DisputeStage, Finance},
};

mod capture;
mod settlement;
mod sweep;

pub(super) use settlement::{order_refunds, verified_capture};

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
        timing: Timing,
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
    use super::sweep::{CLOSE_EXPIRED_UNISSUED_SQL, SWEEP_ISSUED_SQL};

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
