//! Native account API adapters; missing owner contracts refuse without changing state.

#[path = "finance_service.rs"]
mod backend;
#[path = "finance_customer.rs"]
mod customer;
mod pool;
mod port;
mod prices;
mod settlement;
mod trials;

#[cfg(test)]
mod tests;

pub(crate) use df_finance::settlement::{DisputeFact, DisputeStage, RefundFact};
pub(crate) use pool::Finance;
#[cfg(test)]
pub(crate) use prices::DEFAULT_CUSTOMER_PRICES;
pub(crate) use prices::{customer_prices_summary, publish_customer_prices};
pub(crate) use settlement::{Facts, Ledger};
pub(crate) use trials::TrialWorker;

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
