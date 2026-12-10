//! One durable settlement boundary per receipt, shared by every processor.
//!
//! Every refund and dispute event is first recorded as a fact keyed by the processor's own id
//! (`hosted.checkout_refund`, `hosted.checkout_dispute`), then the ledger is reconciled to all the
//! facts of the receipt (`Finance::settle_purchase`), inside the transaction that holds the
//! receipt's row lock. The facts are order-free and idempotent, so the order of delivery, replays
//! and races between processes cannot make the receipt and the ledger diverge: a close delivered
//! before its open is stored final and the late open changes nothing, and the ledger takes back
//! `min(purchase, lost disputes + refunds)` whichever came first. A purchase is posted together
//! with the restrictions its facts already carry, in one ledger transaction, so a credit with a
//! known reversal is never spendable.

use tokio_postgres::Transaction;

use df_types::CheckoutId;

use super::{Processor, provider::Error};
use crate::finance::{DisputeFact, DisputeStage, Facts, Finance, Ledger, RefundFact};

/// The receipt being settled. `keys` are the ledger processor keys its payment may be posted
/// under (the mode key and, in test mode, the key an older build used).
pub(super) struct Receipt<'a> {
    pub(super) processor: Processor,
    pub(super) operation: CheckoutId,
    pub(super) cents: u32,
    pub(super) keys: &'a [&'a str],
}

/// What reconciling the ledger to the receipt's facts found.
pub(super) struct Settled {
    pub(super) ledger: Ledger,
    /// A dispute is open: the credit is frozen until it closes.
    pub(super) is_held: bool,
}

impl Settled {
    /// Nothing is left to spend: every lot was taken back (or none was ever posted for a purchase
    /// whose reversal was already known).
    pub(super) fn is_taken_back(&self) -> bool {
        self.ledger.found && self.ledger.remaining_micro_dollars == 0
    }
}

/// The provider's own times for a fact: when it last changed (orders a dispute's stages and a
/// refund against them) and when a dispute was opened.
#[derive(Debug, Clone, Default)]
pub(super) struct Timing {
    pub(super) changed: Option<String>,
    pub(super) opened: Option<String>,
}

/// What a provider reported about a dispute: one of the ledger's stages, or a case closed without
/// a decision because a replacement case exists (PayPal's `NONE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recorded {
    Stage(DisputeStage),
    /// Held until a case opened after it is recorded for the same receipt; that case then carries
    /// the hold and decides it, so a replaced case never holds for good nor twice.
    Replaced,
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0_u32;
    for &byte in bytes {
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

fn days_in_month(year: u32, month: u32) -> Option<u32> {
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if leap { 29 } else { 28 }),
        _ => None,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses a strict RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.f..fffffffff](Z|+HH:MM|-HH:MM)`) into
/// Unix epoch milliseconds in UTC. Returns `None` on any malformed input (fail closed).
fn parse_rfc3339_utc_ms(raw: &str) -> Option<i128> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = parse_ascii_digits(&bytes[0..4])?;
    let month = parse_ascii_digits(&bytes[5..7])?;
    let day = parse_ascii_digits(&bytes[8..10])?;
    let max_day = days_in_month(year, month)?;
    if day == 0 || day > max_day {
        return None;
    }
    let hour = parse_ascii_digits(&bytes[11..13])?;
    let minute = parse_ascii_digits(&bytes[14..16])?;
    let second = parse_ascii_digits(&bytes[17..19])?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut cursor = 19;
    let mut millis = 0_u32;
    if bytes.get(cursor) == Some(&b'.') {
        cursor += 1;
        let frac_start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        let frac = &bytes[frac_start..cursor];
        if frac.is_empty() || frac.len() > 9 {
            return None;
        }
        let mut scale = 100_u32;
        for &digit in frac.iter().take(3) {
            millis += u32::from(digit - b'0') * scale;
            scale /= 10;
        }
    }
    let tz = &bytes[cursor..];
    let offset_seconds: i64 = match tz {
        [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let tz_hour = parse_ascii_digits(&[*h1, *h2])?;
            let tz_min = parse_ascii_digits(&[*m1, *m2])?;
            if tz_hour > 23 || tz_min > 59 {
                return None;
            }
            let magnitude = i64::from(tz_hour) * 3_600 + i64::from(tz_min) * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    let days = days_from_civil(i64::from(year), month, day);
    let local_seconds =
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second);
    let utc_seconds = local_seconds - offset_seconds;
    Some(i128::from(utc_seconds) * 1_000 + i128::from(millis))
}

fn parse_optional_rfc3339_utc_ms(raw: Option<&str>) -> Result<Option<i128>, Error> {
    match raw {
        None => Ok(None),
        Some(text) => parse_rfc3339_utc_ms(text).map(Some).ok_or(Error::Mismatch),
    }
}

/// Applies provider timestamp ordering to replaced disputes and lost-dispute refund deduplication.
fn resolve_fact_timings(
    facts: &mut Facts,
    replaced: &[bool],
    opened_at: &[Option<i128>],
    refund_times: &[Option<i128>],
) {
    // A replaced case holds until its replacement, a case opened after it, is recorded; from then
    // on only the replacement holds and decides, whatever order the two were delivered in.
    for (index, (dispute, (is_replaced, opened))) in facts
        .disputes
        .iter_mut()
        .zip(replaced.iter().zip(opened_at))
        .enumerate()
    {
        let (true, Some(opened)) = (*is_replaced, *opened) else {
            continue;
        };
        if opened_at
            .iter()
            .enumerate()
            .any(|(other, time)| other != index && time.is_some_and(|time| time > opened))
        {
            dispute.stage = DisputeStage::Released;
        }
    }
    // One debit per money movement. A refund made after a dispute was opened is the merchant
    // resolving that dispute: the same money, already refunded, is not also lost to it. Each lost
    // dispute is reduced by the refunds made since it opened, each refund counted once.
    let mut refunded_since: Vec<(Option<i128>, u64)> = facts
        .refunds
        .iter()
        .zip(refund_times)
        .map(|(refund, time)| (*time, refund.micro_dollars))
        .collect();
    for (dispute, opened) in facts.disputes.iter_mut().zip(opened_at) {
        let Some(opened) = *opened else {
            continue;
        };
        if dispute.stage != DisputeStage::Lost {
            continue;
        }
        for (time, left) in &mut refunded_since {
            if *left == 0 || dispute.micro_dollars == 0 {
                continue;
            }
            if time.is_some_and(|time| time >= opened) {
                let covered = dispute.micro_dollars.min(*left);
                dispute.micro_dollars -= covered;
                *left -= covered;
            }
        }
    }
}

/// Records a dispute at `stage`. A dispute moves from open to a final stage once and never back;
/// a final stage delivered first is kept and the late open only marks that it was seen. With
/// `authoritative` (PayPal), the provider's own update time orders the deliveries: a later one
/// replaces an earlier one, and an older or replayed one never overwrites a newer; without times
/// a later final stage replaces an earlier final one. Returns `Mismatch` when the dispute id
/// already belongs to another receipt.
pub(super) async fn record_dispute(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
    dispute_id: &str,
    cents: u64,
    stage: Recorded,
    authoritative: bool,
    timing: &Timing,
) -> Result<(), Error> {
    let amount = i64::try_from(cents).map_err(|_| Error::Mismatch)?;
    let _ = parse_optional_rfc3339_utc_ms(timing.changed.as_deref())?;
    let _ = parse_optional_rfc3339_utc_ms(timing.opened.as_deref())?;
    let (state, opened) = match stage {
        Recorded::Stage(DisputeStage::Open) => ("open", true),
        Recorded::Stage(DisputeStage::Lost) => ("lost", false),
        Recorded::Stage(DisputeStage::Released) => ("released", false),
        Recorded::Replaced => ("replaced", false),
    };
    let row = transaction
        .query_one(
            "INSERT INTO hosted.checkout_dispute(\
             processor,dispute_id,operation_id,amount_cents,state,opened,provider_time,opened_time\
             ) VALUES($1,$2,$3,$4,$5,$6,$8,$9) \
             ON CONFLICT(processor,dispute_id) DO UPDATE SET \
               opened = checkout_dispute.opened OR excluded.opened, \
               opened_time = coalesce(checkout_dispute.opened_time, excluded.opened_time), \
               state = CASE \
                 WHEN $7 AND checkout_dispute.provider_time IS NOT NULL \
                      AND excluded.provider_time IS NOT NULL \
                   THEN CASE WHEN (excluded.provider_time)::timestamptz >= \
                                  (checkout_dispute.provider_time)::timestamptz \
                             THEN excluded.state ELSE checkout_dispute.state END \
                 WHEN checkout_dispute.state = 'open' OR ($7 AND excluded.state <> 'open') \
                   THEN excluded.state ELSE checkout_dispute.state END, \
               amount_cents = CASE \
                 WHEN $7 AND checkout_dispute.provider_time IS NOT NULL \
                      AND excluded.provider_time IS NOT NULL \
                   THEN CASE WHEN (excluded.provider_time)::timestamptz >= \
                                  (checkout_dispute.provider_time)::timestamptz \
                             THEN excluded.amount_cents ELSE checkout_dispute.amount_cents END \
                 WHEN checkout_dispute.state = 'open' OR ($7 AND excluded.state <> 'open') \
                   THEN excluded.amount_cents ELSE checkout_dispute.amount_cents END, \
               provider_time = CASE \
                 WHEN excluded.provider_time IS NOT NULL \
                      AND (checkout_dispute.provider_time IS NULL \
                           OR (excluded.provider_time)::timestamptz >= \
                              (checkout_dispute.provider_time)::timestamptz) \
                   THEN excluded.provider_time ELSE checkout_dispute.provider_time END \
             RETURNING operation_id",
            &[
                &receipt.processor.name(),
                &dispute_id,
                &&receipt.operation.as_bytes()[..],
                &amount,
                &state,
                &opened,
                &authoritative,
                &timing.changed,
                &timing.opened,
            ],
        )
        .await
        .map_err(Error::Database)?;
    let owner: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
    if owner != receipt.operation.as_bytes() {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Records one refund. Stripe reports the charge's cumulative total under one id, so a larger
/// total raises the row; PayPal reports each refund under its own id, so the receipt's total is
/// the sum of rows. Either way a replay changes nothing.
pub(super) async fn record_refund(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
    refund_id: &str,
    cents: u64,
    replace: bool,
    time: Option<&str>,
) -> Result<(), Error> {
    let amount = i64::try_from(cents).map_err(|_| Error::Mismatch)?;
    let _ = parse_optional_rfc3339_utc_ms(time)?;
    // A total only grows unless the provider's own current reading (`replace`) says otherwise: a
    // refund that failed or was canceled lowers it, and a stale lower total from an event that
    // arrived out of order never does.
    let row = transaction
        .query_one(
            "INSERT INTO hosted.checkout_refund(\
             processor,refund_id,operation_id,amount_cents,provider_time\
             ) VALUES($1,$2,$3,$4,$6) \
             ON CONFLICT(processor,refund_id) DO UPDATE SET \
               amount_cents = CASE WHEN $5 THEN excluded.amount_cents \
                                   ELSE GREATEST(checkout_refund.amount_cents, \
                                                 excluded.amount_cents) END, \
               provider_time = coalesce(checkout_refund.provider_time, excluded.provider_time) \
             RETURNING operation_id",
            &[
                &receipt.processor.name(),
                &refund_id,
                &&receipt.operation.as_bytes()[..],
                &amount,
                &replace,
                &time,
            ],
        )
        .await
        .map_err(Error::Database)?;
    let owner: Vec<u8> = row.try_get(0).map_err(Error::Database)?;
    if owner != receipt.operation.as_bytes() {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// The id prefix of a refund imported from the ledger by migration 0107.
const LEGACY_REFUND_PREFIX: &str = "ledger:";

/// Every fact the receipt recorded, in the ledger's own units.
pub(super) async fn facts(
    transaction: &Transaction<'_>,
    receipt: &Receipt<'_>,
) -> Result<Facts, Error> {
    let operation = &receipt.operation.as_bytes()[..];
    let micro = |cents: i64| -> Result<u64, Error> {
        u64::try_from(cents)
            .map_err(|_| Error::Mismatch)?
            .checked_mul(10_000)
            .ok_or(Error::Mismatch)
    };
    let mut facts = Facts::default();
    let (mut legacy, mut provided) = (0_u64, 0_u64);
    let mut opened_at: Vec<Option<i128>> = Vec::new();
    let mut replaced: Vec<bool> = Vec::new();
    let mut refund_times: Vec<Option<i128>> = Vec::new();
    for row in transaction
        .query(
            "SELECT dispute_id,amount_cents,state,opened_time FROM hosted.checkout_dispute \n\
             WHERE processor=$1 AND operation_id=$2 ORDER BY dispute_id",
            &[&receipt.processor.name(), &operation],
        )
        .await
        .map_err(Error::Database)?
    {
        let opened_raw: Option<String> = row.try_get(3).map_err(Error::Database)?;
        opened_at.push(parse_optional_rfc3339_utc_ms(opened_raw.as_deref())?);
        let state: String = row.try_get(2).map_err(Error::Database)?;
        replaced.push(state == "replaced");
        facts.disputes.push(DisputeFact {
            id: row.try_get(0).map_err(Error::Database)?,
            micro_dollars: micro(row.try_get(1).map_err(Error::Database)?)?,
            stage: match state.as_str() {
                "open" | "replaced" => DisputeStage::Open,
                "lost" => DisputeStage::Lost,
                _ => DisputeStage::Released,
            },
        });
    }
    for row in transaction
        .query(
            "SELECT refund_id,amount_cents,provider_time FROM hosted.checkout_refund \n\
             WHERE processor=$1 AND operation_id=$2 ORDER BY refund_id",
            &[&receipt.processor.name(), &operation],
        )
        .await
        .map_err(Error::Database)?
    {
        let id: String = row.try_get(0).map_err(Error::Database)?;
        let time_raw: Option<String> = row.try_get(2).map_err(Error::Database)?;
        let micro_dollars = micro(row.try_get(1).map_err(Error::Database)?)?;
        if id.starts_with(LEGACY_REFUND_PREFIX) {
            legacy = legacy.checked_add(micro_dollars).ok_or(Error::Mismatch)?;
        } else {
            let parsed_time = parse_optional_rfc3339_utc_ms(time_raw.as_deref())?;
            provided = provided.checked_add(micro_dollars).ok_or(Error::Mismatch)?;
            refund_times.push(parsed_time);
            facts.refunds.push(RefundFact { id, micro_dollars });
        }
    }
    // A refund an earlier build already wrote off was imported under a name of its own. When the
    // processor reports the same refund (a replay, a later cumulative total) it describes the same
    // money, so the imported amount only stands for what the processor's own facts do not yet
    // cover.
    if legacy > provided {
        facts.refunds.push(RefundFact {
            id: format!("{LEGACY_REFUND_PREFIX}remainder"),
            micro_dollars: legacy - provided,
        });
    }
    resolve_fact_timings(&mut facts, &replaced, &opened_at, &refund_times);
    Ok(facts)
}

impl Facts {
    /// Whether the facts end the whole purchase: refunds reaching its amount, or a lost dispute of
    /// all of it.
    pub(super) fn is_wholly_reversed(&self, cents: u32) -> bool {
        let whole = u64::from(cents) * 10_000;
        self.refunds
            .iter()
            .try_fold(0_u64, |sum, refund| sum.checked_add(refund.micro_dollars))
            .is_none_or(|total| total >= whole)
            || self.disputes.iter().any(|dispute| {
                dispute.stage == DisputeStage::Lost && dispute.micro_dollars >= whole
            })
    }
}

impl Settled {
    /// What the ledger reported for `facts`: a dispute is open while any fact says so.
    pub(super) fn of(ledger: Ledger, facts: &Facts) -> Self {
        Self {
            ledger,
            is_held: facts
                .disputes
                .iter()
                .any(|dispute| dispute.stage == DisputeStage::Open),
        }
    }
}

/// Maps a finance port error during settlement reconciliation so terminal closed-loop balance-cap
/// collisions become [`Error::BalanceCapExceeded`] (200 OK + `on_hold` for operator review)
/// instead of looping 503 retries forever.
fn map_finance_error(error: df_portal::app_api::ports::PortError) -> Error {
    if matches!(
        error,
        df_portal::app_api::ports::PortError::Refused(
            df_account_app::wire::Refusal::AmountOutOfRange
        )
    ) {
        Error::BalanceCapExceeded
    } else {
        Error::Finance(error)
    }
}

/// Reconciles the ledger to every fact of the receipt. The caller holds the receipt's row lock
/// (`SELECT ... FOR UPDATE` in `transaction`) until it commits the receipt flags this returns.
pub(super) async fn reconcile(
    transaction: &Transaction<'_>,
    finance: &Finance,
    receipt: &Receipt<'_>,
) -> Result<Settled, Error> {
    let facts = facts(transaction, receipt).await?;
    let ledger = finance
        .settle_purchase(
            receipt.keys,
            &df_commerce::finance_ids::hex(receipt.operation.as_bytes()),
            &facts,
        )
        .await
        .map_err(map_finance_error)?;
    Ok(Settled::of(ledger, &facts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_account_app::wire::Refusal;
    use df_portal::app_api::ports::PortError;

    #[test]
    fn reconcile_maps_amount_out_of_range_to_terminal_balance_cap_exceeded() {
        assert!(matches!(
            map_finance_error(PortError::Refused(Refusal::AmountOutOfRange)),
            Error::BalanceCapExceeded
        ));
        assert!(matches!(
            map_finance_error(PortError::Unavailable),
            Error::Finance(PortError::Unavailable)
        ));
    }

    #[test]
    fn rfc3339_utc_ms_orders_fractional_seconds_and_timezone_offsets_numerically() {
        let base = parse_rfc3339_utc_ms("2026-01-01T10:00:00Z").expect("base UTC");
        let half_second_later =
            parse_rfc3339_utc_ms("2026-01-01T10:00:00.500Z").expect("fractional UTC");
        assert!(
            half_second_later > base,
            "fractional timestamp must sort after whole second"
        );
        assert_eq!(half_second_later - base, 500);
        assert_eq!(
            parse_rfc3339_utc_ms("2026-01-01T10:00:00.5Z"),
            Some(half_second_later)
        );
        assert_eq!(
            parse_rfc3339_utc_ms("2026-01-01T10:00:00.500999999Z"),
            Some(half_second_later)
        );
        assert_eq!(
            parse_rfc3339_utc_ms("2026-01-01T12:00:00+02:00"),
            Some(base)
        );
        assert_eq!(
            parse_rfc3339_utc_ms("2026-01-01T08:00:00-02:00"),
            Some(base)
        );
        assert!(parse_rfc3339_utc_ms("2024-02-29T00:00:00Z").is_some());

        // Malformed timestamps must fail closed.
        for invalid in [
            "",
            "2026-01-01T10:00:00",
            "2026-01-01 10:00:00Z",
            "2026-01-01T10:00:00.Z",
            "2026-01-01T10:00:00.1234567890Z",
            "2025-02-29T00:00:00Z",
            "2026-13-01T10:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T10:00:00+25:00",
            "2026-01-01T10:00:00Zextra",
        ] {
            assert_eq!(parse_rfc3339_utc_ms(invalid), None, "must reject {invalid}");
        }
    }

    #[test]
    fn resolve_fact_timings_handles_fractional_seconds_and_offsets_without_string_order_bugs() {
        let mut facts = Facts {
            disputes: vec![
                DisputeFact {
                    id: "PP-D-REPLACED".into(),
                    micro_dollars: 5_000_000,
                    stage: DisputeStage::Open,
                },
                DisputeFact {
                    id: "PP-D-NEW".into(),
                    micro_dollars: 5_000_000,
                    stage: DisputeStage::Lost,
                },
            ],
            refunds: vec![RefundFact {
                id: "PP-R-1".into(),
                micro_dollars: 5_000_000,
            }],
        };
        let replaced = [true, false];
        // Replaced opened at 10:00:00Z; replacement opened 500ms later (string `.` < `Z`!).
        // Refund occurred at 12:00:00.500+02:00 (exact same UTC instant as replacement opening).
        let opened_at = [
            parse_rfc3339_utc_ms("2026-01-01T10:00:00Z"),
            parse_rfc3339_utc_ms("2026-01-01T10:00:00.500Z"),
        ];
        let refund_times = [parse_rfc3339_utc_ms("2026-01-01T12:00:00.500+02:00")];

        resolve_fact_timings(&mut facts, &replaced, &opened_at, &refund_times);
        assert_eq!(facts.disputes[0].stage, DisputeStage::Released);
        assert_eq!(facts.disputes[1].micro_dollars, 0);
    }
}
