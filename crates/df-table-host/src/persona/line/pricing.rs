//! Price-slot parsing and filling, stall/stock quote bounds checks, and trade consistency checks.

use std::ops::Range;

use crate::persona::line_judges::LineEffects;
use crate::persona::request::{QuoteBounds, QuoteReport};
use crate::state::AppState;

use super::schema::QuoteRecord;

/// A price slot in a line: where the line says an amount, which code puts in from its quotes so
/// the number said is always the one held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PriceSlot {
    /// `{price:N}`: the total of the line's lot N.
    Lot(usize),
    /// `{order_total}`: what all the line's lots come to together.
    OrderTotal,
    /// `{change}`: the change the open terms give back when they settle (`settle_change_cp`),
    /// never the speaker's own arithmetic.
    Change,
}

const ORDER_TOTAL_SLOT: &str = "order_total";
const CHANGE_SLOT: &str = "change";
const LOT_SLOT_PREFIX: &str = "price:";

/// The slots of `line` in order, each with its byte range (braces included), or the first text in
/// braces that is no slot.
fn price_slots(line: &str) -> Result<Vec<(Range<usize>, PriceSlot)>, String> {
    let mut slots = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find('{').map(|at| from + at) {
        let Some(close) = line[open..].find('}').map(|at| open + at) else {
            return Err(line[open..].to_owned());
        };
        let inside = &line[open + 1..close];
        let slot = match inside.strip_prefix(LOT_SLOT_PREFIX) {
            Some(index) => index.parse().map(PriceSlot::Lot).ok(),
            None if inside == ORDER_TOTAL_SLOT => Some(PriceSlot::OrderTotal),
            None => (inside == CHANGE_SLOT).then_some(PriceSlot::Change),
        };
        match slot {
            Some(slot) => slots.push((open..close + 1, slot)),
            None => return Err(line[open..=close].to_owned()),
        }
        from = close + 1;
    }
    Ok(slots)
}

/// Why the line must be worded again because its price slots do not fit the `lots` it quoted: a
/// text in braces that is no slot, a slot for a lot it did not quote, quoted lots it never says,
/// or a total of fewer than two lots.
pub(super) fn price_slot_miss(line: &str, lots: usize) -> Option<String> {
    let slots = match price_slots(line) {
        Ok(slots) => slots,
        Err(text) => {
            return Some(format!(
                "{text} is no price slot: write {{price:N}} or {{order_total}}"
            ));
        }
    };
    if let Some(index) = slots.iter().find_map(|(_, slot)| match slot {
        PriceSlot::Lot(index) if *index >= lots => Some(*index),
        _ => None,
    }) {
        return Some(format!(
            "{{price:{index}}} names a lot you did not quote (you quoted {lots})"
        ));
    }
    if lots > 0 && slots.is_empty() {
        return Some(
            "the line says a price without its slot: write {price:N} where it says a lot's \
             price and {order_total} where it says what lots come to together, never the number"
                .to_owned(),
        );
    }
    let totals = slots.iter().any(|(_, slot)| *slot == PriceSlot::OrderTotal);
    (totals && lots < 2).then(|| {
        "{order_total} is for several lots together; say one lot's price with {price:0}".to_owned()
    })
}

/// The amount each price slot of `line` says, in order, from `totals_cp` (each lot's held total
/// by its place in the quotes, `None` for a lot that was dropped): a lot slot is its lot, and when
/// the line numbers its lot slots past the lots it quoted but has exactly one lot slot for each of
/// them, its lot slots are the lots in order (the line counted its prose, not its quotes). None
/// when any slot cannot be filled: a text in braces that is no slot, a slot for no lot, a dropped
/// lot, or `{change}` when no change is due (`change_cp`). Such a line is never shown with its
/// braces in it.
pub(super) fn slot_amounts(
    line: &str,
    totals_cp: &[Option<u64>],
    change_cp: Option<u64>,
) -> Option<Vec<(Range<usize>, u64)>> {
    let slots = price_slots(line).ok()?;
    let lot_slots = slots
        .iter()
        .filter(|(_, slot)| matches!(slot, PriceSlot::Lot(_)))
        .count();
    let by_place = slots
        .iter()
        .any(|(_, slot)| matches!(slot, PriceSlot::Lot(index) if *index >= totals_cp.len()))
        && lot_slots == totals_cp.len();
    let mut next_lot = 0;
    slots
        .into_iter()
        .map(|(range, slot)| {
            let amount = match slot {
                PriceSlot::Lot(index) => {
                    let lot = if by_place { next_lot } else { index };
                    next_lot += 1;
                    totals_cp.get(lot).copied().flatten()
                }
                PriceSlot::OrderTotal => totals_cp.iter().copied().sum(),
                PriceSlot::Change => change_cp.filter(|cp| *cp > 0),
            };
            amount.map(|cp| (range, cp))
        })
        .collect()
}

/// `line` with its price slots filled ([`slot_amounts`]), each said in the bible's coins; none
/// when a slot cannot be filled.
pub(super) fn fill_price_slots(
    app: &AppState,
    line: &str,
    totals_cp: &[Option<u64>],
    change_cp: Option<u64>,
) -> Option<String> {
    let amounts = slot_amounts(line, totals_cp, change_cp)?;
    let mut filled = String::with_capacity(line.len());
    let mut from = 0;
    for (range, cp) in amounts {
        filled.push_str(&line[from..range.start]);
        filled.push_str(&crate::world::spoken_amount(app, cp));
        from = range.end;
    }
    filled.push_str(&line[from..]);
    Some(filled)
}

/// The totals the line's quotes make before they are held (the model's own, `None` for a quote
/// `report_quote` drops), for whether its slots can be filled at all.
pub(super) fn quoted_totals(quotes: &[QuoteRecord]) -> Vec<Option<u64>> {
    quotes
        .iter()
        .map(|quote| (quote.qty > 0 && !quote.item.trim().is_empty()).then_some(quote.total_cp))
        .collect()
}

/// Why the line must be worded again because the total it states is not one the stall charges:
/// the clamp would change it, so the spoken number and the held quote would disagree.
pub(super) fn quote_retry_reason(
    app: &AppState,
    speaker: &str,
    records: &[QuoteRecord],
) -> Option<String> {
    let mut off: Vec<String> = records
        .iter()
        .filter_map(|record| {
            let proposed = u32::try_from(record.total_cp).ok()?;
            let checked =
                crate::world::check_quote(app, speaker, &record.item, record.qty, proposed)?;
            (checked.clamped_total_cp != proposed).then(|| {
                format!(
                    "you said {proposed} cp for {} {}; the stall's total for that lot is {} cp \
                     (lowest {})",
                    record.qty, record.item, checked.clamped_total_cp, checked.floor_total_cp
                )
            })
        })
        .collect();
    // The model may list the same lot twice; it is named once.
    off.dedup();
    (!off.is_empty()).then(|| format!("{}: say those totals", off.join("; ")))
}

/// Why the line must be worded again because a total it states for the speaker's own stock is not
/// its stock price (`stock_total_cp`, the `now.prices` the line was shown): a plain quote is the
/// stock price, and only a counter to open terms names another (the caller leaves that one be). A
/// lot the bible's stall prices is held by its bounds (`quote_retry_reason`) instead.
pub(super) fn stock_misquote(
    app: &AppState,
    speaker: &str,
    records: &[QuoteRecord],
) -> Option<String> {
    let mut off: Vec<String> = records
        .iter()
        .filter_map(|record| {
            let qty = record.qty;
            let proposed = u32::try_from(record.total_cp).unwrap_or(u32::MAX);
            if crate::world::check_quote(app, speaker, &record.item, qty, proposed).is_some() {
                return None;
            }
            let stock = crate::world::inventory::stock_total_cp(app, speaker, &record.item, qty)?;
            (stock != record.total_cp).then(|| {
                format!(
                    "you said {} cp for {qty} {}; its stock price (now.prices) is {stock} cp",
                    record.total_cp, record.item
                )
            })
        })
        .collect();
    off.dedup();
    (!off.is_empty()).then(|| {
        format!(
            "{}: a price told for your own wares is the stock price, unless the line counters \
             open terms",
            off.join("; ")
        )
    })
}

/// The quote the line made, with the bible's bounds when it knows `speaker`'s stall and the item;
/// the total is held inside them, and both numbers are reported.
pub(super) fn report_quote(
    app: &AppState,
    speaker: &str,
    record: QuoteRecord,
    dropped: &mut Vec<String>,
) -> Option<QuoteReport> {
    if record.qty == 0 || record.item.trim().is_empty() {
        dropped.push("quote:invalid".to_owned());
        return None;
    }
    let proposed = u32::try_from(record.total_cp).unwrap_or(u32::MAX);
    let bounds = crate::world::check_quote(app, speaker, &record.item, record.qty, proposed).map(
        |checked| QuoteBounds {
            clamped_total_cp: checked.clamped_total_cp,
            floor_total_cp: checked.floor_total_cp,
            ask_total_cp: checked.ask_total_cp,
        },
    );
    Some(QuoteReport {
        item: record.item,
        qty: record.qty,
        proposed_total_cp: record.total_cp,
        bounds,
    })
}

/// How what a line says of a trade and what the books record disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DealMismatch {
    /// The line claims a trade the books will not record: an accept that does not settle (the key
    /// says why: `does_not_stand`, `other_terms`, or the books' refusal), a gift that does not
    /// stand, or goods or coins said to change hands that nothing settles (`claims_exchange`).
    Unrecorded(&'static str),
    /// The other way round: an accept the books settle at once in a line that does not say the
    /// trade is done (it refuses, asks for other coins, says it cannot make change).
    Unsaid,
}

impl DealMismatch {
    /// What the line is worded again with.
    pub(super) fn retry_reason(self) -> String {
        match self {
            Self::Unrecorded("other_terms") => "the line agrees but names other goods than the \
                 open terms: accepting the open terms as they stand settles them now (the goods \
                 change hands, and any change comes back as {change}), so say that, or put the \
                 other goods as a counter"
                .to_owned(),
            Self::Unrecorded(why) => format!(
                "the line says a trade is done that does not go through ({why}); it must not say \
                 the trade is done or that anything changed hands: say why it cannot go through, \
                 or put or answer terms instead"
            ),
            Self::Unsaid => "the open terms the other person put settle at once if this line \
                 accepts them: the goods change hands now and any change comes back as {change} \
                 (now.open_deals: settles, change_cp). Accept them and say the trade is done, or \
                 refuse them or put other terms; never say change cannot be made when the books \
                 make it"
                .to_owned(),
        }
    }
}

/// How the line `effects` judge a line of `character` to trade disagree with the books, if they
/// do: an accept that would not settle (`unsettled_accept`); a gift that does not stand
/// (`deal_miss`); goods or coins claimed to change hands that nothing in the line settles, unless
/// the line speaks of terms already settled (`speaks_of_settled`); or, for a line that can be
/// worded again, an accept that settles in words that do not say so.
pub(super) fn deal_mismatch(
    app: &AppState,
    character: &str,
    effects: &LineEffects,
    present_ids: &[String],
    rewordable: bool,
) -> Option<DealMismatch> {
    use crate::world::DealState;
    match effects.deal.as_ref() {
        Some(deal) if deal.state == DealState::Accept => {
            match crate::world::inventory::unsettled_accept(app, character, deal, present_ids) {
                Some(why) => Some(DealMismatch::Unrecorded(why)),
                None => (rewordable && !effects.claims_exchange).then_some(DealMismatch::Unsaid),
            }
        }
        // A gift that stands moves at once: its hand-over is recorded.
        Some(deal) if deal.state == DealState::Gift => {
            crate::world::deal_miss(app, character, deal, present_ids)
                .map(|_| DealMismatch::Unrecorded("does_not_stand"))
        }
        _ if effects.claims_exchange
            && !crate::world::inventory::speaks_of_settled(app, character, present_ids) =>
        {
            Some(DealMismatch::Unrecorded("claims_exchange"))
        }
        _ => None,
    }
}

/// Whether the line haggles: its deal is a counter to open terms, the one line that may name
/// another total than the stock price.
pub(super) fn haggles(effects: &LineEffects) -> bool {
    effects
        .deal
        .as_ref()
        .is_some_and(|deal| deal.state == crate::world::DealState::Counter)
}
