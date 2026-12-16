//! Statements screen, local calendar date range math, and CSV export (plan 9.10).

use super::super::{Effect, Field, Intent, Model, Remote, Screen, Submit};
use crate::{
    api::{ApiCall, Reply},
    wire::{OverviewView, StatementFilter, StatementLine},
};

/// Statement lines kept on screen; older pages stop loading at this bound.
pub const MAXIMUM_STATEMENT_LINES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementsScreen {
    pub lines: Remote<Vec<StatementLine>>,
    pub next_cursor: Option<String>,
    pub more: Submit,
    pub filter: StatementFilter,
    /// The dates as typed (`YYYY-MM-DD`, what a date input holds); applied only by Apply.
    pub from_text: String,
    pub to_text: String,
    /// The instants the shown lines and totals were asked for (the exact UTC instants of the chosen
    /// local days); pagination asks for exactly these, never for what is typed now.
    pub applied_ranges: Vec<crate::wire::InstantRange>,
    /// The first and last local day (days since 1970-01-01) chosen, for the period label.
    pub applied_from_day: Option<i64>,
    pub applied_to_day: Option<i64>,
    pub range_error: Option<RangeError>,
    pub totals: Option<crate::wire::StatementTotals>,
    pub monthly: Vec<crate::wire::MonthlySummary>,
    pub per_campaign: Vec<crate::wire::CampaignSpend>,
    /// What can be spent now (the same server balance the dashboard shows), apart from the period.
    pub overview: Remote<OverviewView>,
}

impl StatementsScreen {
    /// Whether the lines shown were asked for under a filter (so an empty answer is "no matches",
    /// not a new account).
    pub fn is_filtered(&self) -> bool {
        self.filter != StatementFilter::All
            || self.applied_from_day.is_some()
            || self.applied_to_day.is_some()
    }
}

/// Why a typed range cannot be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeError {
    FromNotADate,
    ToNotADate,
    Reversed,
}

const DAY_MS: u64 = 86_400_000;

/// Days since 1970-01-01 of a `YYYY-MM-DD` calendar date; `None` unless it is a real date in
/// 1970..=9999.
pub fn civil_days(text: &str) -> Option<i64> {
    let mut parts = text.trim().splitn(3, '-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day > month_days {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

/// Ranges up to this many days apart are scanned whole; longer ones at their two ends.
const MAXIMUM_DIRECT_DAYS: i64 = 8;

/// The overlap of two sorted lists of disjoint ranges.
fn intersect_ranges(
    first: &[crate::wire::InstantRange],
    second: &[crate::wire::InstantRange],
) -> Vec<crate::wire::InstantRange> {
    let (mut one, mut two) = (0, 0);
    let mut overlap = Vec::new();
    while one < first.len() && two < second.len() {
        let from_ms = first[one].from_ms.max(second[two].from_ms);
        let to_ms = first[one].to_ms.min(second[two].to_ms);
        if from_ms <= to_ms {
            overlap.push(crate::wire::InstantRange { from_ms, to_ms });
        }
        if first[one].to_ms < second[two].to_ms {
            one += 1;
        } else {
            two += 1;
        }
    }
    overlap
}

/// No zone is more than this far from UTC, so a local day lies within it of its UTC day.
const FIFTEEN_HOURS_MS: i64 = 15 * 3_600_000;
/// How far past a day a single open end is scanned for clock changes.
const OPEN_END_WINDOW_MS: i64 = 4 * DAY_MS as i64;

/// What a typed range asks for: the exact UTC instants of the chosen local days, and the days
/// themselves for the period label.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatementBounds {
    /// The union of instant stretches whose local date lies on the chosen days. One stretch
    /// normally; two when a clock change repeats a midnight (the repeated hour belongs to the
    /// earlier day), none when no dates are chosen.
    pub ranges: Vec<crate::wire::InstantRange>,
    /// The first chosen local day (days since 1970-01-01). `None`: no lower bound.
    pub from_day: Option<i64>,
    /// The last chosen local day. `None`: no upper bound.
    pub to_day: Option<i64>,
}

/// The exact instants whose local date lies in `from_day..=to_day` (an open side is unbounded),
/// for a zone given as its offset at an instant. The offset is constant between clock changes, so
/// the instants of a day in each constant stretch are one interval computed from that offset; the
/// stretches are found by sampling hourly and bisecting to the minute where the offset changes.
/// A skipped midnight starts the day after the skip, and a repeated midnight gives two ranges
/// (the repeated hour belongs to the earlier day, which ended first).
pub fn statement_ranges_in(
    from_day: Option<i64>,
    to_day: Option<i64>,
    offset_east_at: &impl Fn(u64) -> i32,
) -> Vec<crate::wire::InstantRange> {
    // A long range is decided at its two ends only: clock changes inside it cannot change which
    // instants qualify, so the days at the start (everything from there on) and at the end
    // (everything up to there) are worked out separately and overlapped. The work is the same
    // few days' scan whether the range is a week or the whole accepted span.
    if let (Some(from), Some(to)) = (from_day, to_day)
        && to - from > MAXIMUM_DIRECT_DAYS
    {
        return intersect_ranges(
            &statement_ranges_in(Some(from), None, offset_east_at),
            &statement_ranges_in(None, Some(to), offset_east_at),
        );
    }
    let day = DAY_MS as i64;

    let (window_start, window_end) = match (from_day, to_day) {
        (Some(from), Some(to)) => (
            from * day - FIFTEEN_HOURS_MS,
            (to + 1) * day + FIFTEEN_HOURS_MS,
        ),
        (Some(from), None) => (
            from * day - FIFTEEN_HOURS_MS,
            from * day + OPEN_END_WINDOW_MS,
        ),
        (None, Some(to)) => (
            (to + 1) * day - OPEN_END_WINDOW_MS,
            (to + 1) * day + FIFTEEN_HOURS_MS,
        ),
        (None, None) => return Vec::new(),
    };
    let window_start = window_start.max(0);
    let offset_at = |instant: i64| i64::from(offset_east_at(u64::try_from(instant).unwrap_or(0)));
    // Where the offset changes: the first minute at the new offset.
    let mut cuts = vec![window_start];
    let mut t = window_start;
    while t < window_end {
        let next = (t + 3_600_000).min(window_end);
        if offset_at(t) != offset_at(next) {
            let (mut before, mut after) = (t, next);
            while after - before > 60_000 {
                let middle = before + (after - before) / 2 / 60_000 * 60_000;
                if offset_at(middle) == offset_at(t) {
                    before = middle;
                } else {
                    after = middle;
                }
            }
            cuts.push(after);
        }
        t = next;
    }
    cuts.push(window_end + 1);
    let mut ranges: Vec<(i64, i64)> = Vec::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1] - 1);
        let offset_ms = offset_at(start) * 60_000;
        // The days' own instants at this stretch's offset: local midnight minus the offset.
        let first = from_day.map_or(start, |from| from * day - offset_ms);
        let last = to_day.map_or(end, |to| (to + 1) * day - offset_ms - 1);
        let (from, to) = (first.max(start), last.min(end));
        if from > to {
            continue;
        }
        match ranges.last_mut() {
            Some(previous) if previous.1 + 1 >= from => previous.1 = previous.1.max(to),
            _ => ranges.push((from, to)),
        }
    }
    let mut ranges: Vec<crate::wire::InstantRange> = ranges
        .into_iter()
        .map(|(from, to)| crate::wire::InstantRange {
            from_ms: u64::try_from(from).unwrap_or(0),
            to_ms: u64::try_from(to).unwrap_or(u64::MAX),
        })
        .collect();
    // An open side has no end: the first range then starts at the dawn of time, the last runs on.
    if to_day.is_none()
        && let Some(last) = ranges.last_mut()
    {
        last.to_ms = u64::MAX;
    }
    if from_day.is_none()
        && let Some(first) = ranges.first_mut()
    {
        first.from_ms = 0;
    }
    ranges
}

/// The bounds of a typed range: an empty box is no bound, a filled box must be a real date, and
/// the range must not run backwards.
pub fn statement_range(
    from_text: &str,
    to_text: &str,
    offset_east_minutes: i32,
) -> Result<StatementBounds, RangeError> {
    statement_range_in(from_text, to_text, |at_ms| {
        crate::money::offset_east_at(at_ms, offset_east_minutes)
    })
}

/// `statement_range` for a zone given as its offset at an instant.
pub fn statement_range_in(
    from_text: &str,
    to_text: &str,
    offset_east_at: impl Fn(u64) -> i32,
) -> Result<StatementBounds, RangeError> {
    let day = |text: &str, error: RangeError| {
        if text.trim().is_empty() {
            Ok(None)
        } else {
            civil_days(text).map(Some).ok_or(error)
        }
    };
    let from_day = day(from_text, RangeError::FromNotADate)?;
    let to_day = day(to_text, RangeError::ToNotADate)?;
    if let (Some(from), Some(to)) = (from_day, to_day)
        && from > to
    {
        return Err(RangeError::Reversed);
    }
    Ok(StatementBounds {
        ranges: statement_ranges_in(from_day, to_day, &offset_east_at),
        from_day,
        to_day,
    })
}

/// One text cell of the CSV. A cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return
/// would be run as a formula by a spreadsheet (campaign names are free text), so it gets a leading
/// apostrophe and stays plain text (OWASP CSV injection guidance); then a cell holding a comma, a
/// quote, a line feed or a carriage return is quoted (RFC 4180). The amount column is built from
/// digits and is never passed through here.
fn csv_field(text: &str) -> String {
    let neutralised = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if neutralised.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralised.replace('"', "\"\""))
    } else {
        neutralised
    }
}

/// The statement lines the screen has loaded, as CSV in the units a customer reads: a local date,
/// a signed plain dollar amount (`-1234.56`: a charge is negative, no currency sign and no
/// thousands separator, so the column is always one number) and plain words. Text fields are
/// quoted when they need it (RFC 4180).
pub fn statements_csv(lines: &[StatementLine], offset_east_minutes: i32) -> String {
    let mut csv = String::from("date,what,campaign,amount,status\n");
    for line in lines {
        let amount = match line.direction {
            // A credit rounds down and a charge up to the cent, as everywhere else (plan 6.4).
            crate::wire::Direction::Credit => crate::money::plain_dollars(
                line.amount_micro_dollars / crate::money::MICRO_DOLLARS_PER_CENT,
                false,
            ),
            crate::wire::Direction::Charge => crate::money::plain_dollars(
                line.amount_micro_dollars
                    .div_ceil(crate::money::MICRO_DOLLARS_PER_CENT),
                true,
            ),
        };
        csv.push_str(&format!(
            "{},{},{},{amount},{}\n",
            csv_field(&crate::money::date_time(line.at_ms, offset_east_minutes)),
            csv_field(crate::copy::category_name(line.category)),
            csv_field(line.campaign_name.as_deref().unwrap_or("")),
            csv_field(crate::copy::line_status(line.status)),
        ));
    }
    csv
}

impl Model {
    pub(super) fn enter_statements(&mut self) -> Vec<Effect> {
        self.screen = Screen::Statements(StatementsScreen {
            lines: Remote::Loading,
            next_cursor: None,
            more: Submit::Idle,
            filter: StatementFilter::All,
            from_text: String::new(),
            to_text: String::new(),
            applied_ranges: Vec::new(),
            applied_from_day: None,
            applied_to_day: None,
            range_error: None,
            totals: None,
            monthly: Vec::new(),
            per_campaign: Vec::new(),
            overview: Remote::Loading,
        });
        vec![
            self.api(ApiCall::Overview),
            self.api(ApiCall::Statements {
                cursor: None,
                filter: StatementFilter::All,
                ranges: None,
            }),
        ]
    }

    pub(super) fn retry_statements(&mut self) -> Vec<Effect> {
        let Screen::Statements(screen) = &self.screen else {
            return Vec::new();
        };
        let filter = screen.filter;
        let bounds = StatementBounds {
            ranges: screen.applied_ranges.clone(),
            from_day: screen.applied_from_day,
            to_day: screen.applied_to_day,
        };
        self.ask_statements(filter, bounds)
    }

    /// Starts the first page of the statement under exactly these bounds; any older answer is
    /// dropped. Dropping it cancels a balance read still on its way too, so a balance not yet shown
    /// is asked for again with the new generation instead of staying "loading".
    fn ask_statements(&mut self, filter: StatementFilter, bounds: StatementBounds) -> Vec<Effect> {
        let Screen::Statements(screen) = &mut self.screen else {
            return Vec::new();
        };
        let is_overview_missing = !matches!(screen.overview, Remote::Ready(_));
        if is_overview_missing {
            screen.overview = Remote::Loading;
        }
        let is_dated = bounds.from_day.is_some() || bounds.to_day.is_some();
        screen.filter = filter;
        screen.applied_ranges.clone_from(&bounds.ranges);
        screen.applied_from_day = bounds.from_day;
        screen.applied_to_day = bounds.to_day;
        screen.lines = Remote::Loading;
        screen.next_cursor = None;
        screen.more = Submit::Idle;
        self.generation += 1;
        let mut effects = vec![
            Effect::CancelPending,
            self.api(ApiCall::Statements {
                cursor: None,
                filter,
                ranges: is_dated.then_some(bounds.ranges),
            }),
        ];
        if is_overview_missing {
            effects.push(self.api(ApiCall::Overview));
        }
        effects
    }

    /// Asks for the statement under a filter and the typed dates, or says what is wrong with the
    /// dates and asks for nothing. The generation moves on, so an older answer that arrives late
    /// can neither replace nor extend the lines of this one.
    fn apply_statement_filter(&mut self, filter: StatementFilter, is_clear: bool) -> Vec<Effect> {
        let offset = self.offset_east_minutes;
        let Screen::Statements(screen) = &mut self.screen else {
            return Vec::new();
        };
        if is_clear {
            screen.from_text.clear();
            screen.to_text.clear();
        }
        let bounds = match statement_range(&screen.from_text, &screen.to_text, offset) {
            Ok(bounds) => bounds,
            Err(error) => {
                screen.range_error = Some(error);
                return Vec::new();
            }
        };
        screen.range_error = None;
        self.ask_statements(filter, bounds)
    }

    pub(super) fn statements_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::LoadOlderStatements, Screen::Statements(screen)) => {
                let Some(cursor) = screen.next_cursor.clone() else {
                    return Vec::new();
                };
                if screen.more.is_sending() {
                    return Vec::new();
                }
                screen.more = Submit::Sending;
                // The page after the lines on screen is asked for under the filter those lines
                // were asked for, not under what is typed in the boxes now.
                let filter = screen.filter;
                let ranges = (screen.applied_from_day.is_some() || screen.applied_to_day.is_some())
                    .then(|| screen.applied_ranges.clone());
                vec![self.api(ApiCall::Statements {
                    cursor: Some(cursor),
                    filter,
                    ranges,
                })]
            }
            (Intent::SetStatementFilter(filter), Screen::Statements(_)) => {
                self.apply_statement_filter(filter, false)
            }
            (Intent::ClearStatementFilters, Screen::Statements(_)) => {
                self.apply_statement_filter(StatementFilter::All, true)
            }
            (Intent::DownloadStatementsCsv, Screen::Statements(screen)) => {
                let Some(lines) = screen.lines.ready() else {
                    return Vec::new();
                };
                vec![Effect::DownloadFile {
                    filename: "dungeonflux-statements.csv".to_owned(),
                    content: statements_csv(lines, self.offset_east_minutes),
                }]
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_statements(&mut self, field: Field, value: &str) -> bool {
        match (&mut self.screen, field) {
            (Screen::Statements(screen), Field::StatementFrom) => {
                value.clone_into(&mut screen.from_text);
                true
            }
            (Screen::Statements(screen), Field::StatementTo) => {
                value.clone_into(&mut screen.to_text);
                true
            }
            (Screen::Statements(screen), Field::AssetKindFilter) => {
                screen.filter = match value {
                    "top_ups" => StatementFilter::TopUps,
                    "spend" => StatementFilter::Spend,
                    _ => StatementFilter::All,
                };
                true
            }
            _ => false,
        }
    }

    pub(super) fn statements_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match (reply, &mut self.screen) {
            (Reply::Overview(result), Screen::Statements(screen)) => {
                screen.overview = Remote::from_result(result);
                Vec::new()
            }
            (
                Reply::Statements {
                    is_continuation,
                    result,
                },
                Screen::Statements(screen),
            ) => {
                // The rows, totals and months are exactly those of the instants asked for (the
                // chosen local days), so nothing is filtered or re-added here.
                match result {
                    Ok(page) => {
                        if !is_continuation {
                            screen.totals = Some(page.totals);
                            screen.monthly = page.monthly.clone();
                            screen.per_campaign = page.per_campaign.clone();
                        }
                        let mut lines = match (is_continuation, &mut screen.lines) {
                            (true, Remote::Ready(lines)) => std::mem::take(lines),
                            _ => Vec::new(),
                        };
                        lines.extend(page.lines);
                        lines.truncate(MAXIMUM_STATEMENT_LINES);
                        screen.next_cursor = page
                            .next_cursor
                            .filter(|_| lines.len() < MAXIMUM_STATEMENT_LINES);
                        screen.lines = Remote::Ready(lines);
                        screen.more = Submit::Idle;
                    }
                    Err(error) if is_continuation => screen.more = Submit::Refused(error),
                    Err(error) => screen.lines = Remote::Failed(error),
                }
                Vec::new()
            }
            (reply, _) => self.campaign_reply(reply),
        }
    }
}
