//! The customer dashboard: balance and trial (with S1's campaign list), add credit and the payment
//! return, pace presets, statements and settings (plan 9.4, 9.7-9.11, J14; decision 26).

use super::{
    Effect, Field, FocusTarget, Form, Intent, Model, Notice, OperationSlot, PendingCheckout,
    Remote, Screen, Submit,
};
use crate::{
    api::{ApiCall, Reply},
    money::parse_dollars,
    route::Route,
    wire::{
        AccountStats, AllocateRequest, ApiError, AssetKind, AssetRow, ChangeEmailRequest,
        ChangePasswordRequest, CheckoutStatus, CheckoutView, CloseAccountRequest,
        CreateCheckoutRequest, CreditOffers, EmailPreferencesRequest, ErrorCode, ExportRequest,
        ExportView, FundingView, LiveSessionRequest, LiveSessionView, OverviewView, PacePreset,
        PlaySessionRow, ProfileRequest, Refusal, RevokeSessionRequest, SetPaceRequest,
        SettingsView, StatementFilter, StatementLine, TableTokenRequest, TableTokenView,
    },
    wire_campaign::{CampaignRole, DashboardView, LobbyView, PendingInvitation},
};

/// Statement lines kept on screen; older pages stop loading at this bound.
pub const MAXIMUM_STATEMENT_LINES: usize = 500;
/// Waits between payment-status reads after returning from checkout (plan 9.8: backoff).
pub const CHECKOUT_POLL_DELAYS_MS: [u32; 8] =
    [1_000, 2_000, 3_000, 5_000, 8_000, 10_000, 10_000, 10_000];
/// Waits between overview reads while the free play credit is still being added.
pub const TRIAL_POLL_DELAYS_MS: [u32; 6] = [2_000, 3_000, 5_000, 8_000, 10_000, 10_000];
/// Waits between status reads while a requested copy of the account's data is prepared. Bounded:
/// after these the page offers "Check again" instead of asking on.
pub const EXPORT_POLL_DELAYS_MS: [u32; 6] = [2_000, 3_000, 5_000, 8_000, 10_000, 10_000];
/// After those the wait doubles from [`TRIAL_POLL_BACKOFF_FIRST_MS`] up to
/// [`TRIAL_POLL_LONGEST_MS`] and stays there: the server retries a failed grant with a growing
/// pause (up to fifteen minutes), so a later read may show it added or refused. Reads go on
/// until the credit reaches a final state or the person leaves the dashboard.
pub const TRIAL_POLL_BACKOFF_FIRST_MS: u32 = 15_000;
/// The longest wait between overview reads while the free play credit may still change.
pub const TRIAL_POLL_LONGEST_MS: u32 = 60_000;

/// The wait before overview read number `polls` (counting from zero) while the credit is
/// pending or delayed.
fn trial_poll_delay(polls: usize) -> u32 {
    TRIAL_POLL_DELAYS_MS.get(polls).copied().unwrap_or_else(|| {
        let doublings = polls - TRIAL_POLL_DELAYS_MS.len();
        TRIAL_POLL_BACKOFF_FIRST_MS
            .saturating_mul(
                1_u32
                    .checked_shl(u32::try_from(doublings).unwrap_or(u32::MAX))
                    .unwrap_or(u32::MAX),
            )
            .min(TRIAL_POLL_LONGEST_MS)
    })
}

/// Whether a failed read is worth asking for again: the server was busy, unreachable or did not
/// say what happened.
fn is_transient(error: &crate::wire::ApiError) -> bool {
    use crate::wire::ErrorCode;
    matches!(
        error.code,
        ErrorCode::Unavailable | ErrorCode::Busy | ErrorCode::UnknownOutcome | ErrorCode::Throttled
    )
}

/// Whether a later read can still change what the dashboard says about the free play credit.
fn trial_may_change(trial: crate::wire::TrialView) -> bool {
    matches!(
        trial,
        crate::wire::TrialView::Pending | crate::wire::TrialView::Delayed
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardScreen {
    pub overview: Remote<OverviewView>,
    /// Overview reads made while the free play credit was still being added.
    pub trial_polls: usize,
    pub campaigns: Remote<DashboardView>,
    pub resume_lobby: Remote<LobbyView>,
    /// The invitation remembered in the join cookie, offered after signing in (S1 P-3).
    pub pending: Remote<PendingInvitation>,
    pub resend: Submit,
    pub is_resent: bool,
    pub join_operation: Remote<String>,
    pub join: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaySessionsScreen {
    pub sessions: Remote<Vec<PlaySessionRow>>,
    pub next_cursor: Option<String>,
    pub more: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetsScreen {
    pub assets: Remote<Vec<AssetRow>>,
    pub next_cursor: Option<String>,
    pub total: u64,
    pub kind: Option<AssetKind>,
    pub more: Submit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountChoice {
    Preset(u32),
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditForm {
    pub offers: Remote<CreditOffers>,
    pub choice: Option<AmountChoice>,
    pub custom: String,
    pub operation: Remote<String>,
    pub submit: Submit,
    /// The amount of an attempt the server may already have seen (resumed after a reload, or sent
    /// with an outcome not yet known): the server binds the operation to it, so it is shown
    /// locked and a freshly issued operation id must not replace the kept one.
    pub locked_cents: Option<u32>,
    /// The browser would not keep, read or drop the attempt reference.
    pub reference_not_kept: bool,
    /// The way to pay the customer chose, among `offers.methods`. One method on offer is chosen
    /// for them.
    pub method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditReturn {
    pub checkout_id: Option<String>,
    pub status: Remote<CheckoutView>,
    /// Status reads made so far; past the last delay the screen offers "Check again".
    pub polls: usize,
}

impl CreditReturn {
    pub fn has_stopped_waiting(&self) -> bool {
        self.polls >= CHECKOUT_POLL_DELAYS_MS.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaceEdit {
    pub campaign_id: String,
    pub preset: PacePreset,
    pub custom: String,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateEdit {
    pub session_id: String,
    pub amount: String,
    pub consents_to_host_spending: bool,
    pub operation: Remote<String>,
    pub submit: Submit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundingScreen {
    pub funding: Remote<FundingView>,
    pub edit: Option<PaceEdit>,
    pub allocation: Option<AllocateEdit>,
    pub saved_campaign: Option<String>,
}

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

/// The prepared copy of the account's data, from the server toward the person's disk. A page cannot
/// see whether a browser saved a file, so `Triggered` means only that the browser was asked to and
/// did not refuse; the copy says "should start" and a refusal is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportDownload {
    Idle,
    /// The copy arrived and the browser has been asked to save it.
    Waiting,
    Triggered,
    Refused,
}

/// Whether a requested copy of the account's data is still being prepared.
fn is_export_pending(screen: &SettingsScreen) -> bool {
    screen
        .export_view
        .as_ref()
        .is_some_and(|view| view.status == crate::wire::ExportStatus::Requested)
}

/// The next status read for a copy still being prepared: one more wait, until the bounded list of
/// waits is used up (then the page offers "Check again").
fn export_poll_effect(screen: &mut SettingsScreen, generation: u64) -> Vec<Effect> {
    if !is_export_pending(screen) {
        return Vec::new();
    }
    let Some(delay_ms) = EXPORT_POLL_DELAYS_MS.get(screen.export_polls).copied() else {
        screen.export_check_pending = false;
        return Vec::new();
    };
    screen.export_polls += 1;
    screen.export_check_pending = true;
    vec![Effect::After {
        generation,
        delay_ms,
    }]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsScreen {
    pub settings: Remote<SettingsView>,
    pub display_name: String,
    pub profile_operation: Remote<String>,
    pub profile: Submit,
    pub is_profile_saved: bool,
    pub revoke: Submit,
    pub revoked: Option<u64>,
    pub close_password: String,
    pub close_understood: bool,
    pub close_operation: Remote<String>,
    pub close: Submit,
    pub new_email: String,
    pub email_password: String,
    pub email_operation: Remote<String>,
    pub email_change: Submit,
    pub is_email_change_sent: bool,
    pub current_password: String,
    pub new_password: String,
    pub new_confirmation: String,
    pub password_change: Submit,
    pub is_password_changed: bool,
    pub product_news: bool,
    pub session_reminders: bool,
    pub preferences_operation: Remote<String>,
    pub preferences: Submit,
    pub is_preferences_saved: bool,
    pub export_password: String,
    pub export_operation: Remote<String>,
    pub export: Submit,
    pub export_view: Option<ExportView>,
    /// Where the prepared copy is on its way to the person's disk.
    pub export_download: ExportDownload,
    /// Status reads made since the copy was last asked for (bounded by `EXPORT_POLL_DELAYS_MS`).
    pub export_polls: usize,
    /// A wait or a status read for the prepared copy is still to come: the page is checking by
    /// itself. False once the bounded checks have all finished.
    pub export_check_pending: bool,
    /// The last status read failed: the page says so and offers "Check again" instead of asking on
    /// by itself.
    pub export_check_failed: bool,
    pub stats: Remote<AccountStats>,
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

pub(super) fn preset_from_name(name: &str) -> Option<PacePreset> {
    [
        PacePreset::Story,
        PacePreset::Immersive,
        PacePreset::Cinematic,
        PacePreset::Custom,
    ]
    .into_iter()
    .find(|preset| crate::copy::preset_value(*preset) == name)
}

/// Only our own pages or a processor's hosted checkout for the offers' mode may receive the
/// browser.
fn is_checkout_destination(url: &str, is_test_mode: bool) -> bool {
    crate::patch::is_allowed_destination(url, is_test_mode)
}

impl Model {
    /// Mints a short-lived signed `DFACCT1:...` grant token and navigates into `/play` with the
    /// account pre-authenticated via the URL fragment.
    pub(super) fn enter_live_play(&mut self) -> Vec<Effect> {
        if self.account().is_none() || self.entering_live_play.is_sending() {
            return Vec::new();
        }
        self.entering_live_play = Submit::Sending;
        vec![self.api(ApiCall::TableToken(TableTokenRequest::default()))]
    }

    pub(super) fn live_play_token(
        &mut self,
        result: Result<TableTokenView, ApiError>,
    ) -> Vec<Effect> {
        match result {
            Ok(view) => {
                self.entering_live_play = Submit::Idle;
                vec![Effect::Leave(format!("/play#account_token={}", view.token))]
            }
            // When the portal has no table grant secret configured yet, still let the tester enter
            // the live `/play` surface directly rather than trapping them on the dashboard.
            Err(error) if error.code == ErrorCode::Unavailable => {
                self.entering_live_play = Submit::Idle;
                vec![Effect::Leave("/play".to_owned())]
            }
            Err(error) => {
                self.entering_live_play = Submit::Refused(error);
                vec![Effect::Focus(FocusTarget::ErrorSummary)]
            }
        }
    }

    /// Starts (or refreshes) an isolated live game session (`/s/<session_id>/tv` and
    /// `/s/<session_id>/play`) with session-bound host and display tokens.
    pub(super) fn start_live_session(
        &mut self,
        session_id: Option<String>,
        adventure_id: Option<String>,
    ) -> Vec<Effect> {
        if self.account().is_none() || self.starting_live_session.is_sending() {
            return Vec::new();
        }
        self.starting_live_session = Submit::Sending;
        vec![self.api(ApiCall::LiveSession(LiveSessionRequest {
            session_id,
            adventure_id,
        }))]
    }

    pub(super) fn live_session_started(
        &mut self,
        result: Result<LiveSessionView, ApiError>,
    ) -> Vec<Effect> {
        match result {
            Ok(view) => {
                self.starting_live_session = Submit::Idle;
                self.live_session = Some(view);
                vec![Effect::Focus(FocusTarget::LiveSession)]
            }
            Err(error) => {
                self.starting_live_session = Submit::Refused(error);
                vec![Effect::Focus(FocusTarget::ErrorSummary)]
            }
        }
    }

    /// Whether the loaded credit offers are in the processors' test mode; false until they load, so
    /// only the live hosts are allowed then.
    pub fn credit_is_test_mode(&self) -> bool {
        matches!(&self.screen, Screen::AddCredit(form)
            if form.offers.ready().is_some_and(|offers| offers.is_test_mode))
    }
}

impl Model {
    /// The browser's answer to a request to save a file: the account page says "started" only now.
    ///
    /// Only a started save uses up the export's operation id and asks for a new one. A refused one
    /// keeps it, so trying again asks the server for the same copy under the same operation id and
    /// spends no further slot.
    pub(super) fn file_save_attempted(&mut self, is_started: bool) -> Vec<Effect> {
        if let Screen::Settings(screen) = &mut self.screen
            && screen.export_download == ExportDownload::Waiting
        {
            if !is_started {
                screen.export_download = ExportDownload::Refused;
                return Vec::new();
            }
            screen.export_download = ExportDownload::Triggered;
            screen.export_operation = Remote::Loading;
            return vec![self.issue_operation(OperationSlot::Export)];
        }
        Vec::new()
    }
}

impl Model {
    /// The first page of the assets of one kind. The generation moves on and pagination starts
    /// over, so a late answer for the kind just left can neither replace nor extend this list.
    fn load_assets(&mut self, kind: Option<AssetKind>) -> Vec<Effect> {
        let Screen::Assets(screen) = &mut self.screen else {
            return Vec::new();
        };
        screen.kind = kind;
        screen.assets = Remote::Loading;
        screen.next_cursor = None;
        screen.total = 0;
        screen.more = Submit::Idle;
        self.generation += 1;
        vec![
            Effect::CancelPending,
            self.api(ApiCall::Assets { kind, cursor: None }),
        ]
    }

    /// "Try again" on a list that failed to load: the same request, under the filter in force, not
    /// the page's default.
    pub(super) fn retry_filtered_list(&mut self) -> Option<Vec<Effect>> {
        if let Screen::Settings(screen) = &mut self.screen
            && is_export_pending(screen)
        {
            // "Check again": read the status now and, if it is still being prepared, poll on.
            screen.export_polls = 0;
            screen.export_check_pending = true;
            screen.export_check_failed = false;
            return Some(vec![self.api(ApiCall::Settings)]);
        }
        match &self.screen {
            Screen::Assets(screen) if matches!(screen.assets, Remote::Failed(_)) => {
                let kind = screen.kind;
                Some(self.load_assets(kind))
            }
            Screen::Statements(screen) if matches!(screen.lines, Remote::Failed(_)) => {
                let filter = screen.filter;
                let bounds = StatementBounds {
                    ranges: screen.applied_ranges.clone(),
                    from_day: screen.applied_from_day,
                    to_day: screen.applied_to_day,
                };
                Some(self.ask_statements(filter, bounds))
            }
            _ => None,
        }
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
}

impl Model {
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
}

impl Model {
    pub(super) fn enter_customer(&mut self, route: Route) -> Vec<Effect> {
        match route {
            Route::Dashboard => {
                self.screen = Screen::Dashboard(DashboardScreen {
                    trial_polls: 0,
                    overview: Remote::Loading,
                    campaigns: Remote::Loading,
                    resume_lobby: Remote::Failed(ApiError::of(ErrorCode::NotFound)),
                    pending: Remote::Loading,
                    resend: Submit::Idle,
                    is_resent: false,
                    join_operation: Remote::Loading,
                    join: Submit::Idle,
                });
                vec![
                    self.api(ApiCall::Overview),
                    self.issue_operation(OperationSlot::Primary),
                    self.api(ApiCall::Dashboard),
                    self.api(ApiCall::JoinPending),
                ]
            }
            Route::AddCredit => {
                self.screen = Screen::AddCredit(CreditForm {
                    offers: Remote::Loading,
                    choice: None,
                    custom: String::new(),
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                    locked_cents: None,
                    reference_not_kept: false,
                    method: None,
                });
                vec![
                    self.api(ApiCall::CreditOffers),
                    self.issue_operation(OperationSlot::Primary),
                    Effect::Recall { checkout: None },
                ]
            }
            Route::CreditReturn { checkout } => {
                let effects = match &checkout {
                    Some(checkout_id) => vec![self.api(ApiCall::Checkout {
                        checkout_id: checkout_id.clone(),
                    })],
                    None => Vec::new(),
                };
                self.screen = Screen::CreditReturn(CreditReturn {
                    status: if checkout.is_some() {
                        Remote::Loading
                    } else {
                        Remote::Failed(ApiError::of(ErrorCode::NotFound))
                    },
                    checkout_id: checkout,
                    polls: 0,
                });
                effects
            }
            Route::Funding => {
                self.screen = Screen::Funding(FundingScreen {
                    funding: Remote::Loading,
                    edit: None,
                    allocation: None,
                    saved_campaign: None,
                });
                vec![self.api(ApiCall::Funding)]
            }
            Route::Statements => {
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
            Route::PlaySessions => {
                self.screen = Screen::PlaySessions(PlaySessionsScreen {
                    sessions: Remote::Loading,
                    next_cursor: None,
                    more: Submit::Idle,
                });
                vec![
                    self.api(ApiCall::PlaySessions { cursor: None }),
                    self.issue_operation(OperationSlot::Primary),
                ]
            }
            Route::Assets => {
                self.screen = Screen::Assets(AssetsScreen {
                    assets: Remote::Loading,
                    next_cursor: None,
                    total: 0,
                    kind: None,
                    more: Submit::Idle,
                });
                vec![self.api(ApiCall::Assets {
                    kind: None,
                    cursor: None,
                })]
            }
            Route::Settings => {
                self.screen = Screen::Settings(SettingsScreen {
                    settings: Remote::Loading,
                    display_name: String::new(),
                    profile_operation: Remote::Loading,
                    profile: Submit::Idle,
                    is_profile_saved: false,
                    revoke: Submit::Idle,
                    revoked: None,
                    close_password: String::new(),
                    close_understood: false,
                    close_operation: Remote::Loading,
                    close: Submit::Idle,
                    new_email: String::new(),
                    email_password: String::new(),
                    email_operation: Remote::Loading,
                    email_change: Submit::Idle,
                    is_email_change_sent: false,
                    current_password: String::new(),
                    new_password: String::new(),
                    new_confirmation: String::new(),
                    password_change: Submit::Idle,
                    is_password_changed: false,
                    product_news: false,
                    session_reminders: true,
                    preferences_operation: Remote::Loading,
                    preferences: Submit::Idle,
                    is_preferences_saved: false,
                    export_password: String::new(),
                    export_operation: Remote::Loading,
                    export: Submit::Idle,
                    export_view: None,
                    export_download: ExportDownload::Idle,
                    export_polls: 0,
                    export_check_pending: false,
                    export_check_failed: false,
                    stats: Remote::Loading,
                });
                vec![
                    self.api(ApiCall::Settings),
                    self.api(ApiCall::AccountStats),
                    self.issue_operation(OperationSlot::Primary),
                    self.issue_operation(OperationSlot::Secondary),
                    self.issue_operation(OperationSlot::Export),
                ]
            }
            Route::Campaign { .. }
            | Route::Lobby { .. }
            | Route::Play { .. }
            | Route::LauncherNew(_)
            | Route::Join { .. } => self.enter_campaign(route),
            _ => Vec::new(),
        }
    }

    pub(super) fn customer_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match (intent, &mut self.screen) {
            (Intent::ResendVerification, _) => self.resend_verification(),
            (Intent::ChooseAmount(_) | Intent::ChooseCustomAmount, Screen::AddCredit(form))
                if form.locked_cents.is_some() =>
            {
                Vec::new()
            }
            (Intent::ChooseAmount(cents), Screen::AddCredit(form)) => {
                form.choice = Some(AmountChoice::Preset(cents));
                form.submit = Submit::Idle;
                Vec::new()
            }
            (Intent::ChooseCustomAmount, Screen::AddCredit(form)) => {
                form.choice = Some(AmountChoice::Custom);
                form.submit = Submit::Idle;
                Vec::new()
            }
            (Intent::StartOver, Screen::AddCredit(form)) => {
                form.locked_cents = None;
                form.submit = Submit::Idle;
                form.operation = Remote::Loading;
                // A create still in flight must not answer for the attempt left behind: the
                // generation moves on, so its late reply is dropped, and the requests are aborted.
                self.generation += 1;
                vec![
                    Effect::CancelPending,
                    Effect::Forget { checkout: None },
                    Effect::IssueOperation {
                        generation: self.generation,
                        slot: OperationSlot::Primary,
                    },
                ]
            }
            (Intent::ChooseMethod(method), Screen::AddCredit(form)) => {
                if form
                    .offers
                    .ready()
                    .is_some_and(|offers| offers.methods.iter().any(|offered| offered.id == method))
                {
                    form.method = Some(method);
                    form.submit = Submit::Idle;
                }
                Vec::new()
            }
            (Intent::EditPace { campaign_id }, Screen::Funding(screen)) => {
                let Some(campaign) = screen.funding.ready().and_then(|funding| {
                    funding
                        .campaigns
                        .iter()
                        .find(|campaign| campaign.campaign_id == campaign_id)
                }) else {
                    return Vec::new();
                };
                if !campaign.can_choose_pace {
                    return Vec::new();
                }
                screen.edit = Some(PaceEdit {
                    preset: campaign.preset,
                    custom: crate::money::cents(u64::from(campaign.ceiling_cents_per_hour))
                        .trim_start_matches('$')
                        .to_owned(),
                    campaign_id,
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                screen.saved_campaign = None;
                vec![self.issue_operation(OperationSlot::Primary)]
            }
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
            (Intent::LoadOlderPlaySessions, Screen::PlaySessions(screen)) => {
                let Some(cursor) = screen.next_cursor.clone() else {
                    return Vec::new();
                };
                if screen.more.is_sending() {
                    return Vec::new();
                }
                screen.more = Submit::Sending;
                vec![self.api(ApiCall::PlaySessions {
                    cursor: Some(cursor),
                })]
            }
            (Intent::SetAssetKind(kind), Screen::Assets(_)) => self.load_assets(kind),
            (Intent::LoadOlderAssets, Screen::Assets(screen)) => {
                let Some(cursor) = screen.next_cursor.clone() else {
                    return Vec::new();
                };
                if screen.more.is_sending() {
                    return Vec::new();
                }
                screen.more = Submit::Sending;
                let kind = screen.kind;
                vec![self.api(ApiCall::Assets {
                    kind,
                    cursor: Some(cursor),
                })]
            }
            (Intent::RevokeSession { session_id }, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeSession(RevokeSessionRequest { session_id }))]
            }
            (Intent::RevokeAllSessions, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeAllSessions)]
            }
            (Intent::RevokeOtherSessions, Screen::Settings(screen)) => {
                if screen.revoke.is_sending() {
                    return Vec::new();
                }
                screen.revoke = Submit::Sending;
                vec![self.api(ApiCall::RevokeOtherSessions)]
            }
            (Intent::EditAllocation { session_id }, Screen::Funding(screen)) => {
                let has_session = screen.funding.ready().is_some_and(|funding| {
                    funding.campaigns.iter().any(|campaign| {
                        campaign
                            .session
                            .as_ref()
                            .is_some_and(|session| session.session_id == session_id)
                    })
                });
                if !has_session {
                    return Vec::new();
                }
                screen.allocation = Some(AllocateEdit {
                    session_id,
                    amount: String::new(),
                    consents_to_host_spending: false,
                    operation: Remote::Loading,
                    submit: Submit::Idle,
                });
                screen.saved_campaign = None;
                vec![self.issue_operation(OperationSlot::Secondary)]
            }
            (Intent::CancelEdit, Screen::Funding(screen)) => {
                screen.edit = None;
                screen.allocation = None;
                Vec::new()
            }
            (intent, _) => self.campaign_intent(intent),
        }
    }

    pub(super) fn edit_customer(&mut self, field: Field, value: &str) -> bool {
        match (&mut self.screen, field) {
            (Screen::AddCredit(form), Field::CustomAmount) if form.locked_cents.is_some() => {}
            (Screen::AddCredit(form), Field::CustomAmount) => {
                value.clone_into(&mut form.custom);
                form.choice = Some(AmountChoice::Custom);
            }
            (Screen::Funding(screen), Field::PacePreset) => {
                if let (Some(edit), Some(preset)) = (screen.edit.as_mut(), preset_from_name(value))
                {
                    edit.preset = preset;
                }
            }
            (Screen::Funding(screen), Field::CustomCeiling) => {
                if let Some(edit) = screen.edit.as_mut() {
                    value.clone_into(&mut edit.custom);
                }
            }
            (Screen::Funding(screen), Field::AllocateAmount) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    value.clone_into(&mut edit.amount);
                }
            }
            (Screen::Settings(screen), Field::DisplayName) => {
                value.clone_into(&mut screen.display_name);
                screen.is_profile_saved = false;
            }
            (Screen::Settings(screen), Field::NewEmail) => {
                value.clone_into(&mut screen.new_email);
                screen.is_email_change_sent = false;
            }
            (Screen::Settings(screen), Field::ClosePassword) => {
                value.clone_into(&mut screen.close_password);
            }
            (Screen::Settings(screen), Field::EmailPassword) => {
                value.clone_into(&mut screen.email_password);
            }
            (Screen::Settings(screen), Field::ExportPassword) => {
                value.clone_into(&mut screen.export_password);
            }
            (Screen::Settings(screen), Field::CurrentPassword) => {
                value.clone_into(&mut screen.current_password);
            }
            (Screen::Settings(screen), Field::Password) => {
                value.clone_into(&mut screen.new_password);
            }
            (Screen::Settings(screen), Field::Confirmation) => {
                value.clone_into(&mut screen.new_confirmation);
            }
            (Screen::Statements(screen), Field::StatementFrom) => {
                value.clone_into(&mut screen.from_text);
            }
            (Screen::Statements(screen), Field::StatementTo) => {
                value.clone_into(&mut screen.to_text);
            }
            (Screen::Statements(screen), Field::AssetKindFilter) => {
                screen.filter = match value {
                    "top_ups" => StatementFilter::TopUps,
                    "spend" => StatementFilter::Spend,
                    _ => StatementFilter::All,
                };
            }
            (Screen::Assets(screen), Field::AssetKindFilter) => {
                screen.kind = match value {
                    "portrait" => Some(AssetKind::Portrait),
                    "scene" => Some(AssetKind::Scene),
                    "music" => Some(AssetKind::Music),
                    "video" => Some(AssetKind::Video),
                    _ => None,
                };
            }
            _ => return self.edit_campaign(field, value),
        }
        true
    }

    pub(super) fn submit_customer(&mut self, form: Form) -> Vec<Effect> {
        let generation = self.generation;
        let account_email = self
            .session
            .ready()
            .and_then(|session| session.account.as_ref())
            .map(|account| account.email.clone());
        let mut remember = None;
        let call = match (&mut self.screen, form) {
            (Screen::AddCredit(form), Form::Credit) => {
                let Some(offers) = form.offers.ready() else {
                    return Vec::new();
                };
                let Some(operation) = form.operation.ready().cloned() else {
                    return Vec::new();
                };
                if form.submit.is_sending() {
                    return Vec::new();
                }
                let amount_cents = match form.choice {
                    Some(AmountChoice::Preset(cents)) => Some(cents),
                    Some(AmountChoice::Custom) => {
                        parse_dollars(&form.custom).ok().filter(|cents| {
                            (offers.custom_minimum_cents..=offers.custom_maximum_cents)
                                .contains(cents)
                        })
                    }
                    None => None,
                };
                let Some(amount_cents) = amount_cents else {
                    form.submit = Submit::Refused(ApiError::refused(Refusal::AmountOutOfRange));
                    return Vec::new();
                };
                // With several ways to pay the customer must have chosen one; none is guessed.
                // A resumed attempt is already issued and replays from the server's own record, so
                // it needs no choice (a record kept before the method was stored has none).
                let needs_choice = offers.methods.len() > 1
                    && form.method.is_none()
                    && form.locked_cents.is_none();
                if (offers.methods.is_empty() && form.locked_cents.is_none()) || needs_choice {
                    form.submit = Submit::Refused(ApiError::refused(Refusal::MethodNotChosen));
                    return Vec::new();
                }
                form.submit = Submit::Sending;
                form.locked_cents = Some(amount_cents);
                // Kept until the outcome is known, so a reload can resume the same operation.
                remember = Some(Effect::Remember {
                    attempt: PendingCheckout {
                        operation: operation.clone(),
                        amount_cents,
                        method: form.method.clone(),
                        account: account_email.clone(),
                    },
                });
                ApiCall::CreateCheckout(CreateCheckoutRequest {
                    amount_cents,
                    operation,
                    method: form.method.clone(),
                })
            }
            (Screen::Funding(screen), Form::Pace) => {
                let Some(funding) = screen.funding.ready() else {
                    return Vec::new();
                };
                let Some(edit) = screen.edit.as_mut() else {
                    return Vec::new();
                };
                let Some(operation) = edit.operation.ready().cloned() else {
                    return Vec::new();
                };
                if edit.submit.is_sending() {
                    return Vec::new();
                }
                let custom_ceiling_cents_per_hour = if edit.preset == PacePreset::Custom {
                    let range = funding.custom_minimum_cents_per_hour
                        ..=funding.custom_maximum_cents_per_hour;
                    match parse_dollars(&edit.custom) {
                        Ok(cents) if range.contains(&cents) => Some(cents),
                        _ => {
                            edit.submit =
                                Submit::Refused(ApiError::refused(Refusal::CeilingOutOfRange));
                            return Vec::new();
                        }
                    }
                } else {
                    None
                };
                edit.submit = Submit::Sending;
                ApiCall::SetPace(SetPaceRequest {
                    campaign_id: edit.campaign_id.clone(),
                    preset: edit.preset,
                    custom_ceiling_cents_per_hour,
                    operation,
                })
            }
            (Screen::Funding(screen), Form::Allocate) => {
                let Some(edit) = screen.allocation.as_mut() else {
                    return Vec::new();
                };
                let Some(operation) = edit.operation.ready().cloned() else {
                    return Vec::new();
                };
                if edit.submit.is_sending() {
                    return Vec::new();
                }
                let Some(amount_cents) =
                    parse_dollars(&edit.amount).ok().filter(|cents| *cents > 0)
                else {
                    edit.submit = Submit::Refused(ApiError::refused(Refusal::AmountOutOfRange));
                    return vec![Effect::Focus(FocusTarget::ErrorSummary)];
                };
                if !edit.consents_to_host_spending {
                    edit.submit = Submit::Refused(ApiError::refused(Refusal::ConsentRequired));
                    return vec![Effect::Focus(FocusTarget::ErrorSummary)];
                }
                edit.submit = Submit::Sending;
                ApiCall::Allocate(AllocateRequest {
                    session_id: edit.session_id.clone(),
                    amount_cents,
                    consents_to_host_spending: true,
                    operation,
                })
            }
            (Screen::Settings(screen), Form::Profile) => {
                let Some(operation) = screen.profile_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.profile.is_sending() {
                    return Vec::new();
                }
                screen.profile = Submit::Sending;
                ApiCall::SaveProfile(ProfileRequest {
                    display_name: screen.display_name.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ChangeEmail) => {
                let Some(operation) = screen.email_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.email_change.is_sending() {
                    return Vec::new();
                }
                if screen.new_email.trim().is_empty() {
                    screen.email_change = Submit::Refused(ApiError::refused(Refusal::EmailEmpty));
                    return Vec::new();
                }
                screen.email_change = Submit::Sending;
                ApiCall::ChangeEmail(ChangeEmailRequest {
                    new_email: screen.new_email.trim().to_owned(),
                    password: screen.email_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ChangePassword) => {
                if screen.password_change.is_sending() {
                    return Vec::new();
                }
                if screen.new_password != screen.new_confirmation {
                    screen.password_change =
                        Submit::Refused(ApiError::refused(Refusal::PasswordMismatch));
                    return Vec::new();
                }
                if screen.new_password.is_empty() {
                    screen.password_change =
                        Submit::Refused(ApiError::refused(Refusal::PasswordTooShort));
                    return Vec::new();
                }
                screen.password_change = Submit::Sending;
                ApiCall::ChangePassword(ChangePasswordRequest {
                    current_password: screen.current_password.clone(),
                    password: screen.new_password.clone(),
                    confirmation: screen.new_confirmation.clone(),
                })
            }
            (Screen::Settings(screen), Form::Preferences) => {
                let Some(operation) = screen.preferences_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.preferences.is_sending() {
                    return Vec::new();
                }
                screen.preferences = Submit::Sending;
                ApiCall::SavePreferences(EmailPreferencesRequest {
                    product_news: screen.product_news,
                    session_reminders: screen.session_reminders,
                    operation,
                })
            }
            (Screen::Settings(screen), Form::Export) => {
                let Some(operation) = screen.export_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.export.is_sending() {
                    return Vec::new();
                }
                screen.export = Submit::Sending;
                ApiCall::RequestExport(ExportRequest {
                    password: screen.export_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::ExportDownload) => {
                let Some(operation) = screen.export_operation.ready().cloned() else {
                    return Vec::new();
                };
                if !screen
                    .export_view
                    .as_ref()
                    .is_some_and(|view| view.status == crate::wire::ExportStatus::Ready)
                {
                    return Vec::new();
                }
                if screen.export.is_sending() {
                    return Vec::new();
                }
                screen.export = Submit::Sending;
                screen.export_download = ExportDownload::Idle;
                ApiCall::DownloadExport(ExportRequest {
                    password: screen.export_password.clone(),
                    operation,
                })
            }
            (Screen::Settings(screen), Form::Close) => {
                let Some(operation) = screen.close_operation.ready().cloned() else {
                    return Vec::new();
                };
                if screen.close.is_sending() {
                    return Vec::new();
                }
                if !screen.close_understood {
                    screen.close =
                        Submit::Refused(ApiError::refused(Refusal::ConfirmationRequired));
                    return Vec::new();
                }
                screen.close = Submit::Sending;
                ApiCall::CloseAccount(CloseAccountRequest {
                    password: screen.close_password.clone(),
                    operation,
                })
            }
            (_, form) => return self.submit_campaign(form),
        };
        let mut effects: Vec<Effect> = remember.into_iter().collect();
        effects.push(Effect::Api { generation, call });
        effects
    }

    /// A checkout attempt the browser kept across a reload: reuse its operation id and amount so
    /// the server replays the same checkout instead of starting a second one.
    pub(super) fn credit_recalled(&mut self, pending: Option<PendingCheckout>) -> Vec<Effect> {
        let Some(PendingCheckout {
            operation,
            amount_cents,
            method,
            account,
        }) = pending
        else {
            return Vec::new();
        };
        // Another person signed in on this tab never resumes someone else's attempt.
        let current = self
            .session
            .ready()
            .and_then(|session| session.account.as_ref())
            .map(|account| account.email.as_str());
        if account.as_deref().is_some_and(|kept| Some(kept) != current) {
            return Vec::new();
        }
        if matches!(self.screen, Screen::CreditReturn(_)) {
            // Back from the payment page and still waiting: replay the same operation.
            // The checkout was issued: the server replays it from its own record, whatever method
            // is named here.
            return vec![self.api(ApiCall::CreateCheckout(CreateCheckoutRequest {
                amount_cents,
                operation,
                method: None,
            }))];
        }
        let Screen::AddCredit(form) = &mut self.screen else {
            return Vec::new();
        };
        form.operation = Remote::Ready(operation);
        // The way to pay comes back with the attempt, so a reload keeps the choice the amount was
        // locked with.
        if method.is_some() {
            form.method = method;
        }
        form.choice = Some(AmountChoice::Custom);
        form.custom = format!("{}.{:02}", amount_cents / 100, amount_cents % 100);
        form.locked_cents = Some(amount_cents);
        Vec::new()
    }

    /// The browser would not start the navigation to the payment page: the attempt is kept, the
    /// form stops sending and says so, and the same submit replays the same checkout.
    pub(super) fn credit_leave_refused(&mut self) -> Vec<Effect> {
        if let Screen::AddCredit(form) = &mut self.screen {
            form.submit = Submit::Refused(ApiError::of(ErrorCode::Unavailable));
            return vec![Effect::Focus(FocusTarget::ErrorSummary)];
        }
        Vec::new()
    }

    /// The browser would not keep, read or drop the checkout reference: say so on the add-credit
    /// screen.
    pub(super) fn credit_reference_not_kept(&mut self) {
        if let Screen::AddCredit(form) = &mut self.screen {
            form.reference_not_kept = true;
        }
    }

    pub(super) fn customer_reply(&mut self, reply: Reply) -> Vec<Effect> {
        let generation = self.generation;
        match (reply, &mut self.screen) {
            (Reply::Overview(result), Screen::Statements(screen)) => {
                screen.overview = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Overview(result), Screen::Dashboard(screen)) => {
                // A failed read keeps the overview already shown (and the polling it called for)
                // instead of replacing a balance with an error.
                let may_change = match (&result, &screen.overview) {
                    (Ok(view), _) => trial_may_change(view.trial),
                    (Err(_), Remote::Ready(held)) => trial_may_change(held.trial),
                    // A first read that failed for a reason that passes is asked for again.
                    (Err(error), _) => is_transient(error),
                };
                if result.is_ok() || !matches!(screen.overview, Remote::Ready(_)) {
                    screen.overview = Remote::from_result(result);
                }
                if may_change {
                    let delay_ms = trial_poll_delay(screen.trial_polls);
                    screen.trial_polls = screen.trial_polls.saturating_add(1);
                    vec![Effect::After {
                        generation,
                        delay_ms,
                    }]
                } else {
                    Vec::new()
                }
            }
            (Reply::Dashboard(result), Screen::Dashboard(screen)) => {
                let resume_session_id = result.as_ref().ok().and_then(|view| {
                    view.campaigns
                        .iter()
                        .find(|campaign| {
                            campaign.role == CampaignRole::Host
                                && !campaign.is_archived
                                && campaign.live_session_id.is_some()
                        })
                        .and_then(|campaign| campaign.live_session_id.clone())
                });
                screen.campaigns = Remote::from_result(result);
                if let Some(session_id) = resume_session_id {
                    screen.resume_lobby = Remote::Loading;
                    vec![self.api(ApiCall::Lobby { session_id })]
                } else {
                    screen.resume_lobby = Remote::Failed(ApiError::of(ErrorCode::NotFound));
                    Vec::new()
                }
            }
            (Reply::Dashboard(result), Screen::LauncherNew(_)) => self.launcher_dashboard(result),
            (Reply::Lobby(result), Screen::Dashboard(screen)) => {
                screen.resume_lobby = Remote::from_result(result);
                Vec::new()
            }
            (Reply::CreditOffers(result), Screen::AddCredit(form)) => {
                form.offers = Remote::from_result(result);
                if let Some(offers) = form.offers.ready() {
                    // Drop a previously selected method that is no longer offered (unless a
                    // saved checkout is locked for replay).
                    if form.locked_cents.is_none()
                        && form.method.as_deref().is_some_and(|selected| {
                            !offers.methods.iter().any(|offered| offered.id == selected)
                        })
                    {
                        form.method = None;
                    }
                    // Offered one way to pay, there is nothing to choose.
                    if let [only] = offers.methods.as_slice() {
                        form.method = Some(only.id.clone());
                    }
                }
                Vec::new()
            }
            (Reply::CheckoutCreated(result), Screen::AddCredit(form)) => match result {
                // An outcome that is not known (or a busy reply while the first request may still
                // be running, or a processor that is unavailable for now) keeps the remembered
                // attempt and its amount; only a definite answer ends it. A good answer binds the
                // attempt to its checkout, which stays kept until the return resolves it.
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::UnknownOutcome | ErrorCode::Busy | ErrorCode::Unavailable
                    ) =>
                {
                    form.submit = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
                Ok(created)
                    if is_checkout_destination(
                        &created.redirect_url,
                        form.offers
                            .ready()
                            .is_some_and(|offers| offers.is_test_mode),
                    ) =>
                {
                    vec![
                        Effect::Bind {
                            checkout: created.checkout_id.clone(),
                        },
                        Effect::Leave(created.redirect_url),
                    ]
                }
                Ok(_) => {
                    form.locked_cents = None;
                    form.submit = Submit::Refused(ApiError::of(ErrorCode::Unavailable));
                    vec![
                        Effect::Forget { checkout: None },
                        Effect::Focus(FocusTarget::ErrorSummary),
                    ]
                }
                Err(error) => {
                    // A definite refusal ends this attempt for good (a page that is over, an amount
                    // that does not match): the next one starts from a fresh operation.
                    form.locked_cents = None;
                    form.submit = Submit::Refused(error);
                    form.operation = Remote::Loading;
                    vec![
                        Effect::Forget { checkout: None },
                        Effect::IssueOperation {
                            generation,
                            slot: OperationSlot::Primary,
                        },
                        Effect::Focus(FocusTarget::ErrorSummary),
                    ]
                }
            },
            (Reply::Checkout(result), Screen::CreditReturn(screen)) => {
                let is_pending =
                    matches!(&result, Ok(view) if view.status == CheckoutStatus::Pending);
                screen.status = Remote::from_result(result);
                match CHECKOUT_POLL_DELAYS_MS.get(screen.polls) {
                    Some(delay_ms) if is_pending => {
                        screen.polls += 1;
                        vec![Effect::After {
                            generation,
                            delay_ms: *delay_ms,
                        }]
                    }
                    // Out of waiting: look at the kept attempt once so the same operation is
                    // replayed alongside the status read ("Check again" lands here again).
                    _ if is_pending => {
                        screen.polls = CHECKOUT_POLL_DELAYS_MS.len();
                        vec![Effect::Recall {
                            checkout: screen.checkout_id.clone(),
                        }]
                    }
                    // A definite status ends the kept attempt; a failed read keeps it. A cancelled
                    // payment keeps it too: the order may still be payable, and the same checkout
                    // is what continuing resumes.
                    _ if screen
                        .status
                        .ready()
                        .is_some_and(|view| view.status != CheckoutStatus::Cancelled) =>
                    {
                        vec![Effect::Forget {
                            checkout: screen.checkout_id.clone(),
                        }]
                    }
                    _ => Vec::new(),
                }
            }
            // The replayed creation on the return screen only confirms the same checkout; a
            // definite refusal ends the kept attempt, an unknown outcome or good answer is a no-op.
            (Reply::CheckoutCreated(Err(error)), Screen::CreditReturn(screen))
                if !matches!(
                    error.code,
                    ErrorCode::UnknownOutcome | ErrorCode::Busy | ErrorCode::Unavailable
                ) =>
            {
                vec![Effect::Forget {
                    checkout: screen.checkout_id.clone(),
                }]
            }
            (Reply::CheckoutCreated(_), Screen::CreditReturn(_)) => Vec::new(),
            (Reply::Funding(result), Screen::Funding(screen)) => {
                screen.funding = Remote::from_result(result);
                Vec::new()
            }
            (Reply::Allocated(result), Screen::Funding(screen)) => match result {
                Ok(funding) => {
                    screen.saved_campaign = screen.allocation.take().and_then(|edit| {
                        funding.campaigns.iter().find_map(|campaign| {
                            let session = campaign.session.as_ref()?;
                            (session.session_id == edit.session_id)
                                .then(|| campaign.campaign_id.clone())
                        })
                    });
                    screen.funding = Remote::Ready(funding);
                    Vec::new()
                }
                Err(error) => {
                    if let Some(edit) = screen.allocation.as_mut() {
                        edit.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PaceSaved(result), Screen::Funding(screen)) => match result {
                Ok(funding) => {
                    screen.saved_campaign = screen.edit.take().map(|edit| edit.campaign_id);
                    screen.funding = Remote::Ready(funding);
                    Vec::new()
                }
                Err(error) => {
                    if let Some(edit) = screen.edit.as_mut() {
                        edit.submit = Submit::Refused(error);
                    }
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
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
            (Reply::AccountStats(result), Screen::Settings(screen)) => {
                screen.stats = Remote::from_result(result);
                Vec::new()
            }
            (
                Reply::PlaySessions {
                    is_continuation,
                    result,
                },
                Screen::PlaySessions(screen),
            ) => {
                match result {
                    Ok(page) => {
                        let mut sessions = match (is_continuation, &mut screen.sessions) {
                            (true, Remote::Ready(rows)) => std::mem::take(rows),
                            _ => Vec::new(),
                        };
                        sessions.extend(page.sessions);
                        screen.next_cursor = page.next_cursor;
                        screen.sessions = Remote::Ready(sessions);
                        screen.more = Submit::Idle;
                    }
                    Err(error) if is_continuation => screen.more = Submit::Refused(error),
                    Err(error) => screen.sessions = Remote::Failed(error),
                }
                Vec::new()
            }
            (
                Reply::Assets {
                    is_continuation,
                    result,
                },
                Screen::Assets(screen),
            ) => {
                match result {
                    Ok(page) => {
                        let mut assets = match (is_continuation, &mut screen.assets) {
                            (true, Remote::Ready(rows)) => std::mem::take(rows),
                            _ => Vec::new(),
                        };
                        assets.extend(page.assets);
                        screen.total = page.total;
                        screen.next_cursor = page.next_cursor;
                        screen.assets = Remote::Ready(assets);
                        screen.more = Submit::Idle;
                    }
                    Err(error) if is_continuation => screen.more = Submit::Refused(error),
                    Err(error) => screen.assets = Remote::Failed(error),
                }
                Vec::new()
            }
            (Reply::Settings(result), Screen::Settings(screen)) => {
                let is_first_read = screen.settings.ready().is_none();
                // The read this check was waiting for has arrived (or failed).
                screen.export_check_pending = false;
                if let Ok(view) = &result {
                    if is_first_read {
                        screen.display_name = view.display_name.clone().unwrap_or_default();
                        screen.product_news = view.email_preferences.product_news;
                        screen.session_reminders = view.email_preferences.session_reminders;
                    }
                    if view.export_status != crate::wire::ExportStatus::NotRequested {
                        screen.export_view = Some(ExportView {
                            status: view.export_status,
                            requested_at_ms: screen
                                .export_view
                                .as_ref()
                                .and_then(|known| known.requested_at_ms),
                        });
                    }
                }
                // A read that fails after the page is up leaves the page as it is, says the status
                // could not be checked and stops asking by itself (no poll is spent unseen).
                let failed_refresh = result.is_err() && !is_first_read;
                if !failed_refresh {
                    screen.settings = Remote::from_result(result);
                }
                screen.export_check_failed = failed_refresh && is_export_pending(screen);
                if failed_refresh {
                    return Vec::new();
                }
                export_poll_effect(screen, generation)
            }

            (Reply::EmailChangeSent(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.email_change = Submit::Idle;
                    screen.is_email_change_sent = true;
                    screen.email_password.clear();
                    Vec::new()
                }
                Err(error) => {
                    screen.email_change = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PasswordChanged(result), Screen::Settings(screen)) => match result {
                Ok(session) => {
                    screen.password_change = Submit::Idle;
                    screen.is_password_changed = true;
                    screen.current_password.clear();
                    screen.new_password.clear();
                    screen.new_confirmation.clear();
                    self.session = Remote::Ready(session);
                    Vec::new()
                }
                Err(error) => {
                    screen.password_change = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::PreferencesSaved(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.preferences = Submit::Idle;
                    screen.is_preferences_saved = true;
                    Vec::new()
                }
                Err(error) => {
                    screen.preferences = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ExportRequested(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    screen.export = Submit::Idle;
                    screen.export_view = Some(view);
                    screen.export_password.clear();
                    screen.export_polls = 0;
                    export_poll_effect(screen, generation)
                }
                Err(error) => {
                    screen.export = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ExportDownloaded(result), Screen::Settings(screen)) => match result {
                Ok(document) => {
                    screen.export = Submit::Idle;
                    screen.export_download = ExportDownload::Waiting;
                    screen.export_password.clear();
                    // The operation id stays until the browser reports the link was created and
                    // clicked (`file_save_attempted`): if it cannot, trying again asks for this
                    // same copy under it and spends nothing.
                    vec![Effect::DownloadFile {
                        filename: document.filename,
                        content: document.document,
                    }]
                }
                Err(error) => {
                    screen.export = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::ProfileSaved(result), Screen::Settings(screen)) => match result {
                Ok(_) => {
                    screen.profile = Submit::Idle;
                    screen.is_profile_saved = true;
                    screen.profile_operation = Remote::Loading;
                    vec![
                        self.issue_operation(OperationSlot::Primary),
                        self.api(ApiCall::Session),
                    ]
                }
                Err(error) => {
                    screen.profile = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::Revoked(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    screen.revoke = Submit::Idle;
                    screen.revoked = Some(view.revoked);
                    vec![self.api(ApiCall::Settings)]
                }
                Err(error) => {
                    screen.revoke = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (Reply::Closed(result), Screen::Settings(screen)) => match result {
                Ok(view) => {
                    self.notice = Some(Notice::AccountClosed {
                        delete_after_ms: view.delete_after_ms,
                    });
                    self.session = Remote::Loading;
                    self.route = Route::SignedOut;
                    self.screen = Screen::Booting;
                    vec![
                        Effect::CancelPending,
                        Effect::PushUrl(Route::SignedOut.path()),
                        self.api(ApiCall::Session),
                    ]
                }
                Err(error) => {
                    screen.close_password.clear();
                    screen.close = Submit::Refused(error);
                    vec![Effect::Focus(FocusTarget::ErrorSummary)]
                }
            },
            (reply, _) => self.campaign_reply(reply),
        }
    }

    pub(super) fn timer_fired(&mut self) -> Vec<Effect> {
        match &self.screen {
            Screen::Settings(screen) if is_export_pending(screen) => {
                vec![self.api(ApiCall::Settings)]
            }
            Screen::CreditReturn(CreditReturn {
                checkout_id: Some(checkout_id),
                ..
            }) => vec![self.api(ApiCall::Checkout {
                checkout_id: checkout_id.clone(),
            })],
            Screen::Lobby(_) => self.refresh_lobby(),
            Screen::Play(_) => self.refresh_play(),
            Screen::Dashboard(screen)
                if match &screen.overview {
                    Remote::Ready(view) => trial_may_change(view.trial),
                    Remote::Failed(error) => is_transient(error),
                    Remote::Loading => false,
                } =>
            {
                vec![self.api(ApiCall::Overview)]
            }
            _ => Vec::new(),
        }
    }
}
