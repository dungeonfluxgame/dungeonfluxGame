//! Read-only accounting exports and operator liability reports.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use tokio_postgres::Client;

use crate::service::FinanceError;

pub mod reserve;

/// One journal side for deterministic cents-based exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalSide {
    pub entry_id: String,
    pub line_no: i16,
    pub period_id: i32,
    pub date: String,
    pub description: String,
    pub account_code: i16,
    pub account_name: String,
    pub micro_dollars: i64,
}

/// Reads journal lines for one accounting period, ordered for byte-stable regeneration.
pub async fn journal_sides(
    client: &Client,
    period_id: i32,
) -> Result<Vec<JournalSide>, FinanceError> {
    if !(200001..=999912).contains(&period_id) {
        return Err(FinanceError::ReconciliationPeriod);
    }
    let rows = client
        .query(
            "SELECT encode(e.entry_id, 'hex'), l.line_no, e.period_id, \
                    to_char(to_timestamp(e.recorded_at_ms / 1000.0) \
                    AT TIME ZONE finance.time_zone_at(e.recorded_at_ms), 'YYYY-MM-DD'), \
                    e.kind, a.code, a.name, l.amount_micro_dollars \
               FROM finance.journal_entry e \
               JOIN finance.journal_line l ON l.entry_id = e.entry_id \
               JOIN finance.account_key k ON k.key_id = l.key_id \
               JOIN finance.ledger_account a ON a.code = k.code \
              WHERE e.period_id = $1 AND a.book = 'general' \
              ORDER BY e.entry_id, l.line_no",
            &[&period_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| JournalSide {
            entry_id: row.get(0),
            line_no: row.get(1),
            period_id: row.get(2),
            date: row.get(3),
            description: row.get(4),
            account_code: row.get(5),
            account_name: row.get(6),
            micro_dollars: row.get(7),
        })
        .collect())
}

/// Returns the generic double-entry journal CSV with stable ids and integer cents.
pub fn generic_journal_csv(sides: &[JournalSide]) -> String {
    let mut csv = String::with_capacity(96 + sides.len() * 128);
    csv.push_str(
        "line_id,period_id,date,entry_id,line_no,description,account_code,account,amount_cents\n",
    );
    let mut entry_totals = BTreeMap::<&str, (i64, &JournalSide)>::new();
    for side in sides {
        let cents = rounded_cents(side.micro_dollars);
        let entry = entry_totals
            .entry(side.entry_id.as_str())
            .or_insert((0, side));
        entry.0 += cents;
        write_generic_row(
            &mut csv,
            &side.entry_id,
            side.line_no,
            side.period_id,
            &side.date,
            &side.description,
            side.account_code,
            &side.account_name,
            cents,
        );
    }
    for (entry_id, (cents, source)) in entry_totals {
        if cents != 0 {
            let rounding_cents = rounded_cents(-cents * 10_000);
            let _infallible = write!(csv, "{entry_id}-0,{},", source.period_id);
            write_csv_field(&mut csv, &source.date);
            let _infallible = write!(csv, ",{entry_id},0,");
            write_csv_field_suffixed(&mut csv, &source.description, " cent rounding");
            csv.push_str(",5700,rounding,");
            let _infallible = writeln!(csv, "{rounding_cents}");
        }
    }
    csv
}

/// Returns the Wave transaction import CSV: one account/amount row per entry side.
pub fn wave_transaction_csv(sides: &[JournalSide], account_map: &[(i16, String)]) -> String {
    let mut csv = String::with_capacity(48 + sides.len() * 96);
    csv.push_str("date,description,account,amount,line_id\n");
    let mut entry_totals = BTreeMap::<&str, (i64, &JournalSide)>::new();
    for side in sides {
        let cents = rounded_cents(side.micro_dollars);
        let entry = entry_totals
            .entry(side.entry_id.as_str())
            .or_insert((0, side));
        entry.0 += cents;
        let account = account_map
            .iter()
            .find(|(code, _)| *code == side.account_code)
            .map_or(side.account_name.as_str(), |(_, name)| name.as_str());
        write_csv_field(&mut csv, &side.date);
        csv.push(',');
        write_csv_field(&mut csv, &side.description);
        csv.push(',');
        write_csv_field(&mut csv, account);
        let _infallible = writeln!(csv, ",{cents},{}-{}", side.entry_id, side.line_no);
    }
    for (entry_id, (cents, source)) in entry_totals {
        if cents != 0 {
            let rounding_cents = rounded_cents(-cents * 10_000);
            let account = account_map
                .iter()
                .find(|(code, _)| *code == 5700)
                .map_or("rounding", |(_, name)| name.as_str());
            write_csv_field(&mut csv, &source.date);
            csv.push(',');
            write_csv_field_suffixed(&mut csv, &source.description, " cent rounding");
            csv.push(',');
            write_csv_field(&mut csv, account);
            let _infallible = writeln!(csv, ",{rounding_cents},{entry_id}-0");
        }
    }
    csv
}

#[allow(
    clippy::too_many_arguments,
    reason = "Internal CSV row writer takes the exact 8 column values of JournalSide."
)]
fn write_generic_row(
    csv: &mut String,
    entry_id: &str,
    line_no: i16,
    period_id: i32,
    date: &str,
    description: &str,
    account_code: i16,
    account_name: &str,
    cents: i64,
) {
    let _infallible = write!(csv, "{entry_id}-{line_no},{period_id},");
    write_csv_field(csv, date);
    let _infallible = write!(csv, ",{entry_id},{line_no},");
    write_csv_field(csv, description);
    let _infallible = write!(csv, ",{account_code},");
    write_csv_field(csv, account_name);
    let _infallible = writeln!(csv, ",{cents}");
}

fn rounded_cents(micro_dollars: i64) -> i64 {
    let whole_cents = micro_dollars / 10_000;
    let remainder = micro_dollars % 10_000;
    if remainder.abs() < 5_000 {
        whole_cents
    } else if micro_dollars < 0 {
        whole_cents - 1
    } else {
        whole_cents + 1
    }
}

fn write_csv_field(out: &mut String, value: &str) {
    if value.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in value.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
    } else {
        out.push_str(value);
    }
}

fn write_csv_field_suffixed(out: &mut String, value: &str, suffix: &str) {
    if value.contains([',', '"', '\n', '\r']) || suffix.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for part in [value, suffix] {
            for ch in part.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
        }
        out.push('"');
    } else {
        out.push_str(value);
        out.push_str(suffix);
    }
}

#[cfg(test)]
mod tests {
    use super::{JournalSide, generic_journal_csv, wave_transaction_csv};

    fn side(entry: &str, line: i16, amount: i64) -> JournalSide {
        JournalSide {
            entry_id: entry.to_owned(),
            line_no: line,
            period_id: 202610,
            date: "2026-10-25".to_owned(),
            description: "purchase, confirmed".to_owned(),
            account_code: 1100,
            account_name: "processor_clearing".to_owned(),
            micro_dollars: amount,
        }
    }

    #[test]
    fn exports_have_stable_line_ids_and_integer_cents() {
        let sides = [side("ab12", 1, 1_234_567), side("ab12", 2, -1_234_567)];
        let first = generic_journal_csv(&sides);
        assert_eq!(first, generic_journal_csv(&sides));
        assert!(first.contains(
            "ab12-1,202610,2026-10-25,ab12,1,\"purchase, confirmed\",1100,processor_clearing,123"
        ));
        assert!(first.contains(
            "ab12-2,202610,2026-10-25,ab12,2,\"purchase, confirmed\",1100,processor_clearing,-123"
        ));
        let wave = wave_transaction_csv(&sides, &[(1100, "Stripe clearing".to_owned())]);
        assert!(wave.contains("2026-10-25,\"purchase, confirmed\",Stripe clearing,123,ab12-1"));
    }

    #[test]
    fn cents_rounding_adds_a_stable_balancing_5700_side() {
        let sides = [
            side("ab34", 1, 6_000),
            side("ab34", 2, 6_000),
            side("ab34", 3, -12_000),
        ];
        let csv = generic_journal_csv(&sides);
        assert!(csv.contains(
            "ab34-0,202610,2026-10-25,ab34,0,\"purchase, confirmed cent rounding\",5700,rounding,-1"
        ));
        assert_eq!(csv, generic_journal_csv(&sides));
    }
}
