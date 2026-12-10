//! Customer-safe reads of the ledger for the account pages: the statement lines and their totals,
//! the published preset prices, a table's pot and the one write the spending page makes (putting
//! credit into a table). Amounts are micro-dollars; the types carry no table fee, multiplier or
//! provider, and no database-driver type: failures are [`ReadError`] and [`AllocateError`].
//!
//! A statement line is one thing that happened to the payer's money:
//!
//! - an entry of the journal as the payer's own balances saw it (a purchase, a trial or goodwill
//!   credit, a technical credit, a settlement or a meter charge at a table, or an account
//!   settlement for a draft portrait): the net on the payer's liability keys (purchased and
//!   promotional: available, allocated, reserved, frozen, account-reserved, owned directly or
//!   through an allocation, as [`FinanceService::account_overview`] reads them), settled;
//! - a refund the processor made on its own (`external_refund`): the whole amount that left through
//!   the processor, including what the company covered, refunded;
//! - a refund the customer asked for (`finance.refund_lot`): pending until the processor paid it,
//!   then refunded, principal and tax;
//! - a hold still open: on one of the payer's table allocations, or on the account itself (a draft
//!   portrait): a pending charge for what is held and not yet charged or released.
//!
//! A refund is dated by what happened: a paid refund by the time it was paid, one still waiting by
//! the time it was asked for.
//!
//! Page and sums are read in one statement, so they describe one snapshot. Only settled and
//! refunded lines are summed.

use serde_json::json;

use df_commerce::digest::business_key;
use df_commerce::finance_ids::{EntryId, EventId, OperationKey, PayerId, SessionKey};
use df_commerce::funding_flows::{AllocateRequest, Consent, FundingRefusal, plan_allocation};

use crate::ports::{FencePort, MediaPort, MemberPort};
use crate::service::{FinanceError, FinanceService};
use crate::wire::parse_allocate_snapshot;

/// The payer's liability keys, as `account_overview` reads them.
const PAYER_CODES: &str = "2110,2120,2130,2140,2150,2210,2220,2230";

/// A table's pot lasts less than this many minutes at its hourly maximum: funds are low
/// (`planning/finance-ledger-research.md` section 10, `funds.low_runway_minutes`).
pub const LOW_RUNWAY_MINUTES: u64 = 10;

/// Besides the next meter interval's charge, a pot must hold this essential reserve (the proposed
/// `pacing.essential_reserve_micro_dollars` of the same section).
pub const ESSENTIAL_RESERVE_MICRO_DOLLARS: u64 = 100_000;

/// The length of one meter interval (`meter.interval_seconds`, section 13.1): time is charged and
/// held a minute at a time.
pub const METER_INTERVAL_SECONDS: u64 = 60;

/// Why a customer read did not answer. Nothing changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadError {
    /// The database did not answer; `sqlstate` is its code when it gave one.
    Unavailable { sqlstate: Option<String> },
    /// A stored row was not one this read understands.
    InvalidRecord,
}

fn read_failed(error: tokio_postgres::Error) -> ReadError {
    ReadError::Unavailable {
        sqlstate: error.as_db_error().map(|db| db.code().code().to_owned()),
    }
}

fn amount(value: i64) -> Result<u64, ReadError> {
    u64::try_from(value).map_err(|_| ReadError::InvalidRecord)
}

/// Which direction of money a statement shows. Refunds are in `All` only: they are neither
/// top-ups nor spend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementFilter {
    All,
    TopUps,
    Spend,
}

impl StatementFilter {
    const fn text(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::TopUps => "top_ups",
            Self::Spend => "spend",
        }
    }
}

/// What a statement line was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementCategory {
    TableTime,
    Narration,
    SceneImage,
    /// A portrait picture made for a hero before any table.
    Portrait,
    Music,
    Purchase,
    TrialCredit,
    GoodwillCredit,
    TechnicalCredit,
    Refund,
}

impl StatementCategory {
    fn parse(text: &str) -> Result<Self, ReadError> {
        Ok(match text {
            "table_time" => Self::TableTime,
            "narration" => Self::Narration,
            "scene_image" => Self::SceneImage,
            "portrait" => Self::Portrait,
            "music" => Self::Music,
            "purchase" => Self::Purchase,
            "trial_credit" => Self::TrialCredit,
            "goodwill_credit" => Self::GoodwillCredit,
            "technical_credit" => Self::TechnicalCredit,
            "refund" => Self::Refund,
            _ => return Err(ReadError::InvalidRecord),
        })
    }
}

/// Whether a line added to the balance or spent from it. A refund line is a credit line: the
/// refunded amount of the statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementDirection {
    Credit,
    Charge,
}

impl StatementDirection {
    fn parse(text: &str) -> Result<Self, ReadError> {
        match text {
            "credit" => Ok(Self::Credit),
            "charge" => Ok(Self::Charge),
            _ => Err(ReadError::InvalidRecord),
        }
    }
}

/// How final a line is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementStatus {
    /// Posted and final.
    Settled,
    /// A hold still open, or a refund the processor has not paid: may still change.
    Pending,
    /// A refund the processor paid.
    Refunded,
}

impl StatementStatus {
    fn parse(text: &str) -> Result<Self, ReadError> {
        match text {
            "settled" => Ok(Self::Settled),
            "pending" => Ok(Self::Pending),
            "refunded" => Ok(Self::Refunded),
            _ => Err(ReadError::InvalidRecord),
        }
    }
}

/// Where the next page of a statement starts: strictly older than this line.
///
/// Text form: the line's time in milliseconds, a dot and the line's id in 32 lowercase hex
/// digits (`1767225600000.00ff...`). [`Self::parse`] accepts exactly that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatementCursor {
    at_ms: i64,
    entry: [u8; 16],
}

impl StatementCursor {
    /// The cursor as text.
    pub fn render(&self) -> String {
        format!(
            "{}.{}",
            self.at_ms,
            df_commerce::finance_ids::hex(&self.entry)
        )
    }

    /// The cursor `render` made; `None` for any other text.
    pub fn parse(text: &str) -> Option<Self> {
        let (at, entry) = text.split_once('.')?;
        let at_ms: i64 = at.parse().ok().filter(|at| *at >= 0)?;
        let entry: [u8; 16] = df_commerce::finance_ids::unhex(entry)?.try_into().ok()?;
        Some(Self { at_ms, entry })
    }
}

/// One statement line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StatementRow {
    /// The line's own id: a journal entry, a refund lot or a reservation.
    pub entry: [u8; 16],
    /// When it happened, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    pub category: StatementCategory,
    pub direction: StatementDirection,
    /// Always positive; the direction says which way it went.
    pub amount_micro_dollars: u64,
    /// The campaign it belongs to, when it belongs to one.
    pub campaign: Option<[u8; 16]>,
    pub status: StatementStatus,
}

/// The sum of the filtered range's settled and refunded lines of one UTC month (`YYYY-MM`),
/// category, direction and campaign, so a caller builds totals, the monthly summary and spend per
/// campaign from them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatementSum {
    /// The UTC month of the lines, `YYYY-MM`.
    pub month: String,
    pub category: StatementCategory,
    pub direction: StatementDirection,
    /// The campaign the lines belong to; `None` for money that belongs to none (a purchase, a
    /// portrait for a hero, a refund).
    pub campaign: Option<[u8; 16]>,
    /// The sum, in micro-dollars, always positive.
    pub micro_dollars: u64,
}

/// A page of lines, newest first, and the sums over the whole filtered range, from one snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StatementPage {
    pub rows: Vec<StatementRow>,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<StatementCursor>,
    pub sums: Vec<StatementSum>,
}

/// The published customer preset prices, in micro-dollars per table-hour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishedPresets {
    /// What the Story preset costs per table-hour, in micro-dollars; the same for the next two.
    pub story_micro_dollars: u64,
    pub immersive_micro_dollars: u64,
    pub cinematic_micro_dollars: u64,
    /// The price version is still proposed pilot pricing.
    pub is_proposed_pilot: bool,
}

/// The pace a table was opened at: the one `finance.session_pace` recorded when its funding opened,
/// whatever the campaign's setting is now. A funding opened before that record existed has none:
/// its pace is the preset whose price in its pinned price version equals its hourly maximum, else
/// custom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinnedPace {
    Story,
    Immersive,
    Cinematic,
    Custom,
}

/// How funded a table is, at its hourly maximum.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FundsState {
    Funded,
    Low,
    FundingRequired,
}

/// What the payer has spent, by the same lines as the statement's spend (settled charges only).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpendSummary {
    /// Spent since the first moment of the current UTC calendar month, in micro-dollars.
    pub this_month_micro_dollars: u64,
    /// Spent in all, in micro-dollars.
    pub lifetime_micro_dollars: u64,
    /// The part of the lifetime spend made at tables (not on a hero's portrait).
    pub at_tables_micro_dollars: u64,
}

/// What a table's pot holds, what one payer put in it, and the policy it was opened with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionPot {
    /// What every active allocation of the table holds unreserved, in micro-dollars.
    pub pot_available_micro_dollars: u64,
    /// What is reserved by requests still in flight.
    pub open_holds_micro_dollars: u64,
    /// What the table has been charged so far (requests and time).
    pub spent_micro_dollars: u64,
    /// What the payer put into the pot.
    pub own_allocation_micro_dollars: u64,
    /// What of the payer's own allocation is still unreserved.
    pub own_remaining_micro_dollars: u64,
    /// The hourly maximum the session was opened with: the one an allocation consents to.
    pub hourly_ceiling_micro_dollars: u64,
    /// The pace the table was opened at (see [`PinnedPace`]).
    pub pace: PinnedPace,
    /// Whether the table's members see each person's contribution.
    pub contributions_visible: bool,
}

/// How funded a pot of `pot_micro_dollars` is at `hourly_micro_dollars` per hour, and how many
/// whole minutes it lasts at that rate (`None` when there is no rate). Funding is required when the
/// pot cannot hold the next meter interval's charge plus the essential reserve (section 10: "the
/// next meter interval or the essential reserve cannot be held"); funds are low when the runway is
/// under [`LOW_RUNWAY_MINUTES`].
pub fn funds_state(pot_micro_dollars: u64, hourly_micro_dollars: u64) -> (FundsState, Option<u32>) {
    let runway = pot_micro_dollars
        .saturating_mul(60)
        .checked_div(hourly_micro_dollars)
        .map(|minutes| u32::try_from(minutes).unwrap_or(u32::MAX));
    let next_interval = hourly_micro_dollars
        .saturating_mul(METER_INTERVAL_SECONDS)
        .div_ceil(3_600);
    let state = match runway {
        _ if pot_micro_dollars < ESSENTIAL_RESERVE_MICRO_DOLLARS.saturating_add(next_interval) => {
            FundsState::FundingRequired
        }
        None => FundsState::FundingRequired,
        Some(minutes) if u64::from(minutes) < LOW_RUNWAY_MINUTES => FundsState::Low,
        Some(_) => FundsState::Funded,
    };
    (state, runway)
}

/// How an allocation was answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AllocateOutcome {
    /// The credit moved now.
    Applied,
    /// The same request (payer, operation, table, amount) was applied before; nothing moved now.
    Replayed,
}

/// Why an allocation did not happen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AllocateError {
    /// The payer is not an active member of the table's campaign now. Nothing moved.
    NotMember,
    /// The session has no open funding. Nothing moved.
    SessionNotOpen,
    /// The operation was used before for another table or another amount. Nothing moved.
    RequestConflict,
    /// The ledger refused the allocation (not enough credit, a restricted payer). Nothing moved.
    Refused(FundingRefusal),
    /// The database did not answer before anything was committed. Nothing moved.
    Unavailable { sqlstate: Option<String> },
    /// The commit was sent and its answer was lost: the credit may or may not have moved. Retrying
    /// the same operation resolves it.
    Unknown { sqlstate: Option<String> },
}

fn not_committed(error: FinanceError) -> AllocateError {
    match error {
        FinanceError::Funding(FundingRefusal::SessionNotOpen) => AllocateError::SessionNotOpen,
        FinanceError::Funding(refusal) => AllocateError::Refused(refusal),
        FinanceError::Boundary { sqlstate, .. } => AllocateError::Unavailable {
            sqlstate: Some(sqlstate),
        },
        _ => AllocateError::Unavailable { sqlstate: None },
    }
}

fn database_error(error: tokio_postgres::Error) -> AllocateError {
    AllocateError::Unavailable {
        sqlstate: error.as_db_error().map(|db| db.code().code().to_owned()),
    }
}

/// The session and the amount an allocation entry moved, by its business key (`$1`).
const APPLIED_ALLOCATION_SQL: &str = "SELECT e.session_id, \
                        coalesce(sum(l.amount_micro_dollars) FILTER (WHERE k.code IN (2110,2210)), \
                                 0)::bigint \
                   FROM finance.journal_entry e \
                   JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                   JOIN finance.account_key k ON k.key_id = l.key_id \
                  WHERE e.kind = 'allocation' AND e.business_key = $1 \
                  GROUP BY e.entry_id, e.session_id";

/// What an earlier allocation with the same payer and operation did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppliedAllocation {
    /// None was applied.
    No,
    /// The same table and amount were applied.
    Same,
    /// The operation was applied for another table or amount.
    Different,
}

/// The CTE list of the payer's statement lines, ending in `lines`: `$1` is the payer.
fn lines_ctes() -> String {
    format!(
        "WITH mine AS (\
            SELECT e.entry_id, e.kind, e.reason, e.effective_at_ms AS at_ms, e.campaign_id, \
                   sum(l.amount_micro_dollars)::bigint AS net \
              FROM finance.journal_line l \
              JOIN finance.account_key k ON k.key_id = l.key_id \
              JOIN finance.journal_entry e ON e.entry_id = l.entry_id \
              LEFT JOIN finance.allocation a ON a.allocation_id = k.allocation_id \
             WHERE (k.payer_account_id = $1 OR a.payer_account_id = $1) \
               AND k.code IN ({PAYER_CODES}) \
               AND e.kind IN ('purchase','trial_grant','goodwill_grant','customer_credit', \
                              'settlement','meter_charge','account_settlement') \
             GROUP BY e.entry_id, e.kind, e.reason, e.effective_at_ms, e.campaign_id), \
         journal AS (\
            SELECT m.entry_id, m.at_ms, m.campaign_id, \
                   CASE m.kind \
                     WHEN 'purchase' THEN 'purchase' \
                     WHEN 'trial_grant' THEN 'trial_credit' \
                     WHEN 'goodwill_grant' THEN 'goodwill_credit' \
                     WHEN 'customer_credit' THEN CASE WHEN m.reason = 'credit_goodwill' \
                          THEN 'goodwill_credit' ELSE 'technical_credit' END \
                     WHEN 'meter_charge' THEN 'table_time' \
                     WHEN 'account_settlement' THEN 'portrait' \
                     ELSE CASE \
                          WHEN u.units IS NULL OR jsonb_typeof(u.units) <> 'object' \
                               THEN 'narration' \
                          WHEN EXISTS (SELECT 1 FROM jsonb_object_keys(u.units) unit \
                                       WHERE unit LIKE 'image%') THEN 'scene_image' \
                          WHEN EXISTS (SELECT 1 FROM jsonb_object_keys(u.units) unit \
                                       WHERE unit LIKE 'music%') THEN 'music' \
                          ELSE 'narration' END END AS category, \
                   CASE WHEN m.kind IN ('settlement','meter_charge','account_settlement') \
                        THEN 'charge' \
                        ELSE 'credit' END AS direction, \
                   abs(m.net) AS amount, 'settled'::text AS status \
              FROM mine m \
              LEFT JOIN LATERAL (SELECT x.units FROM finance.usage_event x \
                                  WHERE x.entry_id = m.entry_id LIMIT 1) u ON true \
             WHERE (m.kind IN ('settlement','meter_charge','account_settlement') \
                    AND m.net > 0) \
                OR (m.kind IN ('purchase','trial_grant','goodwill_grant','customer_credit') \
                    AND m.net < 0)), \
         external AS (\
            SELECT e.entry_id, e.effective_at_ms AS at_ms, NULL::bytea AS campaign_id, \
                   'refund'::text AS category, 'credit'::text AS direction, \
                   abs(sum(l.amount_micro_dollars))::bigint AS amount, 'refunded'::text AS status \
              FROM finance.journal_entry e \
              JOIN finance.journal_line l ON l.entry_id = e.entry_id \
              JOIN finance.account_key k ON k.key_id = l.key_id AND k.code = 1100 \
             WHERE e.kind = 'external_refund' AND e.stream_kind = 'payer' AND e.stream_id = $1 \
             GROUP BY e.entry_id, e.effective_at_ms \
            HAVING sum(l.amount_micro_dollars) <> 0), \
         asked AS (\
            SELECT rl.refund_lot_id AS entry_id, \
                   CASE WHEN rl.state = 'paid' THEN rl.updated_at_ms \
                        ELSE r.requested_at_ms END AS at_ms, \
                   NULL::bytea AS campaign_id, 'refund'::text AS category, \
                   'credit'::text AS direction, \
                   (rl.principal_micro_dollars + rl.tax_micro_dollars)::bigint AS amount, \
                   CASE WHEN rl.state = 'paid' THEN 'refunded' ELSE 'pending' END AS status \
              FROM finance.refund_lot rl \
              JOIN finance.refund r ON r.refund_id = rl.refund_id \
             WHERE r.payer_account_id = $1 \
               AND rl.state IN ('pending','unknown','manual_pending','blocked_by_dispute', \
                                'failed_review','paid')), \
         holds AS (\
            SELECT v.reservation_id AS entry_id, v.admitted_at_ms AS at_ms, sf.campaign_id, \
                   CASE WHEN v.kind = 'time' THEN 'table_time' ELSE 'narration' END AS category, \
                   'charge'::text AS direction, \
                   sum(rs.held_micro_dollars - rs.charged_micro_dollars \
                       - rs.released_micro_dollars)::bigint AS amount, \
                   'pending'::text AS status \
              FROM finance.reservation_share rs \
              JOIN finance.allocation a ON a.allocation_id = rs.allocation_id \
                   AND a.payer_account_id = $1 \
              JOIN finance.reservation v ON v.reservation_id = rs.reservation_id \
                   AND v.state = 'held' \
              LEFT JOIN finance.session_funding sf ON sf.session_id = v.session_id \
             GROUP BY v.reservation_id, v.admitted_at_ms, v.kind, sf.campaign_id \
            HAVING sum(rs.held_micro_dollars - rs.charged_micro_dollars \
                       - rs.released_micro_dollars) > 0), \
         account_holds AS (\
            SELECT v.reservation_id AS entry_id, v.admitted_at_ms AS at_ms, \
                   NULL::bytea AS campaign_id, 'portrait'::text AS category, \
                   'charge'::text AS direction, \
                   sum(ars.held_micro_dollars - ars.charged_micro_dollars \
                       - ars.released_micro_dollars)::bigint AS amount, \
                   'pending'::text AS status \
              FROM finance.account_reservation_share ars \
              JOIN finance.reservation v ON v.reservation_id = ars.reservation_id \
                   AND v.state = 'held' \
             WHERE ars.account_id = $1 \
             GROUP BY v.reservation_id, v.admitted_at_ms \
            HAVING sum(ars.held_micro_dollars - ars.charged_micro_dollars \
                       - ars.released_micro_dollars) > 0), \
         lines AS (\
            SELECT * FROM journal UNION ALL SELECT * FROM external \
            UNION ALL SELECT * FROM asked UNION ALL SELECT * FROM holds \
            UNION ALL SELECT * FROM account_holds)"
    )
}

/// The range and direction filter of a statement, over `$2` (direction) and `$3` / `$4` (the first
/// and last instants of each range, the same length; none means every line).
const RANGE: &str = "($2::text = 'all' \
                      OR ($2::text = 'top_ups' AND direction = 'credit' AND category <> 'refund') \
                      OR ($2::text = 'spend' AND direction = 'charge')) \
                     AND (cardinality($3::bigint[]) = 0 OR EXISTS ( \
                          SELECT 1 FROM unnest($3::bigint[], $4::bigint[]) AS r(from_ms, to_ms) \
                           WHERE at_ms >= r.from_ms AND at_ms <= r.to_ms))";

impl<F: FencePort, M: MediaPort, S: MemberPort> FinanceService<F, M, S> {
    /// One page (at most `limit` lines) of the payer's statement, newest first, filtered by
    /// direction and the union of `ranges` (each the first and last instant included, in
    /// milliseconds; none means every line), with the sums over the whole filtered set, all from
    /// one snapshot.
    pub async fn statement_page(
        &self,
        payer: PayerId,
        filter: StatementFilter,
        ranges: &[(i64, i64)],
        after: Option<StatementCursor>,
        limit: u32,
    ) -> Result<StatementPage, ReadError> {
        let payer = &payer.as_bytes()[..];
        let direction = filter.text();
        let from_ms: Vec<i64> = ranges.iter().map(|range| range.0).collect();
        let to_ms: Vec<i64> = ranges.iter().map(|range| range.1).collect();
        let cursor_at = after.map(|cursor| cursor.at_ms);
        let cursor_entry = after.map(|cursor| cursor.entry.to_vec());
        let fetch = i64::from(limit) + 1;
        let found = self
            .client()
            .query(
                &format!(
                    "{}, page AS (SELECT * FROM lines WHERE {RANGE} \
                        AND ($5::bigint IS NULL OR (at_ms, entry_id) < ($5::bigint, $6::bytea)) \
                      ORDER BY at_ms DESC, entry_id DESC LIMIT $7), \
                     sums AS (SELECT to_char(to_timestamp(at_ms / 1000.0) AT TIME ZONE 'UTC', \
                                             'YYYY-MM') AS month, category, direction, \
                                     campaign_id, sum(amount)::bigint AS amount \
                                FROM lines WHERE {RANGE} AND status IN ('settled', 'refunded') \
                               GROUP BY 1, 2, 3, 4) \
                     SELECT 'row', entry_id, at_ms, category, direction, amount, campaign_id, \
                            status, NULL::text FROM page \
                     UNION ALL \
                     SELECT 'sum', NULL::bytea, NULL::bigint, category, direction, amount, \
                            campaign_id, NULL::text, month FROM sums",
                    lines_ctes()
                ),
                &[
                    &payer,
                    &direction,
                    &from_ms,
                    &to_ms,
                    &cursor_at,
                    &cursor_entry,
                    &fetch,
                ],
            )
            .await
            .map_err(read_failed)?;
        let mut rows = Vec::new();
        let mut sums = Vec::new();
        for row in &found {
            let part: String = row.try_get(0).map_err(read_failed)?;
            let category: String = row.try_get(3).map_err(read_failed)?;
            let line_direction: String = row.try_get(4).map_err(read_failed)?;
            let value: i64 = row.try_get(5).map_err(read_failed)?;
            let campaign: Option<Vec<u8>> = row.try_get(6).map_err(read_failed)?;
            let campaign = campaign
                .map(|id| id.try_into().map_err(|_| ReadError::InvalidRecord))
                .transpose()?;
            if part == "sum" {
                sums.push(StatementSum {
                    month: row
                        .try_get::<_, Option<String>>(8)
                        .map_err(read_failed)?
                        .ok_or(ReadError::InvalidRecord)?,
                    category: StatementCategory::parse(&category)?,
                    direction: StatementDirection::parse(&line_direction)?,
                    campaign,
                    micro_dollars: amount(value)?,
                });
                continue;
            }
            let entry: Vec<u8> = row.try_get(1).map_err(read_failed)?;
            let status: String = row.try_get(7).map_err(read_failed)?;
            rows.push(StatementRow {
                entry: entry.try_into().map_err(|_| ReadError::InvalidRecord)?,
                at_ms: amount(row.try_get(2).map_err(read_failed)?)?,
                category: StatementCategory::parse(&category)?,
                direction: StatementDirection::parse(&line_direction)?,
                amount_micro_dollars: amount(value)?,
                campaign,
                status: StatementStatus::parse(&status)?,
            });
        }
        rows.sort_by_key(|row| std::cmp::Reverse((row.at_ms, row.entry)));
        sums.sort_by(|left, right| {
            right.month.cmp(&left.month).then_with(|| {
                (left.category as u8, left.direction as u8)
                    .cmp(&(right.category as u8, right.direction as u8))
            })
        });
        let next = if rows.len() > limit as usize {
            rows.truncate(limit as usize);
            rows.last().map(|last| StatementCursor {
                at_ms: i64::try_from(last.at_ms).unwrap_or(i64::MAX),
                entry: last.entry,
            })
        } else {
            None
        };
        Ok(StatementPage { rows, next, sums })
    }

    /// The sums of the payer's whole filtered range (see [`StatementSum`]), without a page.
    pub async fn statement_sums_for(
        &self,
        payer: PayerId,
        filter: StatementFilter,
        ranges: &[(i64, i64)],
    ) -> Result<Vec<StatementSum>, ReadError> {
        Ok(self
            .statement_page(payer, filter, ranges, None, 0)
            .await?
            .sums)
    }

    /// The preset prices of the latest published price version in effect, or `None` when none is
    /// published (or its presets are not the three customer presets).
    pub async fn published_presets(&self) -> Result<Option<PublishedPresets>, ReadError> {
        let now_ms = self.now_ms();
        let Some(row) = self
            .client()
            .query_opt(
                "SELECT presets::text, proposed_pilot FROM finance.price_version \
                  WHERE status = 'published' AND currency = 'USD' AND effective_from_ms <= $1 \
                  ORDER BY effective_from_ms DESC, price_version_id DESC LIMIT 1",
                &[&now_ms],
            )
            .await
            .map_err(read_failed)?
        else {
            return Ok(None);
        };
        let presets = preset_prices(&row.try_get::<_, String>(0).map_err(read_failed)?)?;
        Ok(
            presets.map(|(story, immersive, cinematic)| PublishedPresets {
                story_micro_dollars: story,
                immersive_micro_dollars: immersive,
                cinematic_micro_dollars: cinematic,
                is_proposed_pilot: row.try_get(1).unwrap_or(true),
            }),
        )
    }

    /// The pots of the open session fundings among `sessions`, and what `payer` put in each, in
    /// one read. A session with no open funding (not funded yet, or over) has no entry.
    pub async fn session_pots(
        &self,
        sessions: &[SessionKey],
        payer: PayerId,
    ) -> Result<Vec<(SessionKey, SessionPot)>, ReadError> {
        let ids: Vec<Vec<u8>> = sessions
            .iter()
            .map(|session| session.as_bytes().to_vec())
            .collect();
        let rows = self
            .client()
            .query(
                "SELECT s.session_id, s.hourly_ceiling_micro_dollars, s.contributions_visible, \
                        s.charged_total_micro_dollars + s.meter_charged_micro_dollars, \
                        coalesce((SELECT sum(b.natural_micro_dollars) FROM finance.allocation a \
                           JOIN finance.account_key k ON k.allocation_id = a.allocation_id \
                           JOIN finance.account_balance b ON b.key_id = k.key_id \
                          WHERE a.session_id = s.session_id AND a.status = 'active' \
                            AND k.code IN (2120,2220)), 0)::bigint, \
                        coalesce((SELECT sum(b.natural_micro_dollars) FROM finance.allocation a \
                           JOIN finance.account_key k ON k.allocation_id = a.allocation_id \
                           JOIN finance.account_balance b ON b.key_id = k.key_id \
                          WHERE a.session_id = s.session_id AND a.status = 'active' \
                            AND k.code IN (2130,2230)), 0)::bigint, \
                        coalesce((SELECT a.drawn_micro_dollars FROM finance.allocation a \
                          WHERE a.session_id = s.session_id AND a.payer_account_id = $2), 0), \
                        coalesce((SELECT sum(b.natural_micro_dollars) FROM finance.allocation a \
                           JOIN finance.account_key k ON k.allocation_id = a.allocation_id \
                           JOIN finance.account_balance b ON b.key_id = k.key_id \
                          WHERE a.session_id = s.session_id AND a.payer_account_id = $2 \
                            AND a.status = 'active' AND k.code IN (2120,2220)), 0)::bigint, \
                        v.presets::text, p.pace \
                   FROM finance.session_funding s \
                   JOIN finance.price_version v ON v.price_version_id = s.price_version_id \
                   LEFT JOIN finance.session_pace p ON p.session_id = s.session_id \
                  WHERE s.session_id = ANY($1) AND s.status = 'open'",
                &[&ids, &&payer.as_bytes()[..]],
            )
            .await
            .map_err(read_failed)?;
        rows.iter()
            .map(|row| {
                let session: Vec<u8> = row.try_get(0).map_err(read_failed)?;
                let value = |index: usize| -> Result<u64, ReadError> {
                    amount(row.try_get::<_, i64>(index).map_err(read_failed)?)
                };
                let hourly = value(1)?;
                let presets = preset_prices(&row.try_get::<_, String>(8).map_err(read_failed)?)?;
                let recorded: Option<String> = row.try_get(9).map_err(read_failed)?;
                let pace = match (recorded.as_deref(), presets) {
                    (Some("story"), _) => PinnedPace::Story,
                    (Some("immersive"), _) => PinnedPace::Immersive,
                    (Some("cinematic"), _) => PinnedPace::Cinematic,
                    (Some("custom"), _) => PinnedPace::Custom,
                    (Some(_), _) => return Err(ReadError::InvalidRecord),
                    (None, Some((story, _, _))) if story == hourly => PinnedPace::Story,
                    (None, Some((_, immersive, _))) if immersive == hourly => PinnedPace::Immersive,
                    (None, Some((_, _, cinematic))) if cinematic == hourly => PinnedPace::Cinematic,
                    (None, _) => PinnedPace::Custom,
                };
                Ok((
                    SessionKey::from_slice(&session).ok_or(ReadError::InvalidRecord)?,
                    SessionPot {
                        hourly_ceiling_micro_dollars: hourly,
                        pace,
                        contributions_visible: row.try_get(2).map_err(read_failed)?,
                        spent_micro_dollars: value(3)?,
                        pot_available_micro_dollars: value(4)?,
                        open_holds_micro_dollars: value(5)?,
                        own_allocation_micro_dollars: value(6)?,
                        own_remaining_micro_dollars: value(7)?,
                    },
                ))
            })
            .collect()
    }

    /// The payer's spend this month, in all and at tables, from the statement's own lines, so it
    /// can never disagree with the Activity list.
    pub async fn spend_summary(&self, payer: PayerId) -> Result<SpendSummary, ReadError> {
        let row = self
            .client()
            .query_one(
                &format!(
                    "{} SELECT \
                        coalesce(sum(amount) FILTER (WHERE at_ms >= (extract(epoch FROM \
                            date_trunc('month', clock_timestamp() AT TIME ZONE 'UTC') \
                            AT TIME ZONE 'UTC') * 1000)::bigint), 0)::bigint, \
                        coalesce(sum(amount), 0)::bigint, \
                        coalesce(sum(amount) FILTER (WHERE category <> 'portrait'), 0)::bigint \
                       FROM lines WHERE direction = 'charge' AND status = 'settled'",
                    lines_ctes()
                ),
                &[&&payer.as_bytes()[..]],
            )
            .await
            .map_err(read_failed)?;
        let value = |index: usize| -> Result<u64, ReadError> {
            amount(row.try_get::<_, i64>(index).map_err(read_failed)?)
        };
        Ok(SpendSummary {
            this_month_micro_dollars: value(0)?,
            lifetime_micro_dollars: value(1)?,
            at_tables_micro_dollars: value(2)?,
        })
    }

    /// What each of `sessions` cost the payer's own balances: the settled spend, in micro-dollars,
    /// for the sessions that have any. The same net as the statement's spend lines.
    pub async fn session_spends(
        &self,
        payer: PayerId,
        sessions: &[SessionKey],
    ) -> Result<Vec<(SessionKey, u64)>, ReadError> {
        let ids: Vec<Vec<u8>> = sessions
            .iter()
            .map(|session| session.as_bytes().to_vec())
            .collect();
        let rows = self
            .client()
            .query(
                &format!(
                    "SELECT n.session_id, sum(n.net)::bigint FROM (\
                     SELECT e.entry_id, e.session_id, sum(l.amount_micro_dollars) AS net \
                       FROM finance.journal_entry e \
                       JOIN finance.journal_line l ON l.entry_id = e.entry_id \
                       JOIN finance.account_key k ON k.key_id = l.key_id \
                       LEFT JOIN finance.allocation a ON a.allocation_id = k.allocation_id \
                      WHERE e.session_id = ANY($2) AND e.kind IN ('settlement', 'meter_charge') \
                        AND (k.payer_account_id = $1 OR a.payer_account_id = $1) \
                        AND k.code IN ({PAYER_CODES}) \
                      GROUP BY e.entry_id, e.session_id) n \
                    WHERE n.net > 0 GROUP BY n.session_id"
                ),
                &[&&payer.as_bytes()[..], &ids],
            )
            .await
            .map_err(read_failed)?;
        rows.iter()
            .map(|row| {
                let session: Vec<u8> = row.try_get(0).map_err(read_failed)?;
                Ok((
                    SessionKey::from_slice(&session).ok_or(ReadError::InvalidRecord)?,
                    amount(row.try_get(1).map_err(read_failed)?)?,
                ))
            })
            .collect()
    }

    /// Whether an allocation with this payer and operation was applied, and if so whether it was
    /// this table and amount. Read-only; [`Self::allocate_at_session_policy`] decides the same way
    /// under its locks.
    pub async fn applied_allocation(
        &self,
        payer: PayerId,
        session: SessionKey,
        operation: OperationKey,
        amount_micro_dollars: u64,
    ) -> Result<AppliedAllocation, ReadError> {
        let key = business_key("allocation", &[payer.as_bytes(), operation.as_bytes()]);
        let Some(row) = self
            .client()
            .query_opt(APPLIED_ALLOCATION_SQL, &[&key.as_slice()])
            .await
            .map_err(read_failed)?
        else {
            return Ok(AppliedAllocation::No);
        };
        let applied_session: Option<Vec<u8>> = row.try_get(0).map_err(read_failed)?;
        let applied_amount: i64 = row.try_get(1).map_err(read_failed)?;
        Ok(
            if applied_session.as_deref() == Some(&session.as_bytes()[..])
                && u64::try_from(applied_amount) == Ok(amount_micro_dollars)
            {
                AppliedAllocation::Same
            } else {
                AppliedAllocation::Different
            },
        )
    }

    /// Whether a card dispute on one of the payer's purchases is still open.
    pub async fn has_open_dispute(&self, payer: PayerId) -> Result<bool, ReadError> {
        self.client()
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM finance.dispute d \
                   JOIN finance.funding_lot l ON l.lot_id = d.lot_id \
                  WHERE l.payer_account_id = $1 AND d.status = 'open')",
                &[&&payer.as_bytes()[..]],
            )
            .await
            .map_err(read_failed)?
            .try_get(0)
            .map_err(read_failed)
    }

    /// Moves `amount_micro_dollars` of the payer's own credit into the pot of an open session, on
    /// the consent the payer gave to the session's own policy: the hourly and session ceilings
    /// and the approval threshold it was opened with.
    ///
    /// One transaction, under the payer's and the session's finance locks, decides everything:
    ///
    /// 1. A request already applied (the same payer and `operation`) is answered
    ///    [`AllocateOutcome::Replayed`] when it moved the same amount into the same table, even if
    ///    the payer's credit is spent since, and is [`AllocateError::RequestConflict`] when it
    ///    named another table or amount.
    /// 2. The session must have open funding ([`AllocateError::SessionNotOpen`]): a table that is
    ///    not funded yet is told apart from one the payer has no part in.
    /// 3. The payer must be an active member of the table's campaign now
    ///    ([`AllocateError::NotMember`]); the membership rows stay locked until the commit.
    /// 4. The ledger plans and posts the allocation, or refuses it.
    pub async fn allocate_at_session_policy(
        &mut self,
        payer: PayerId,
        session: SessionKey,
        operation: OperationKey,
        amount_micro_dollars: u64,
    ) -> Result<AllocateOutcome, AllocateError> {
        let event_id = EventId::from_array(self.id());
        let entry_id = EntryId::from_array(self.id());
        let new_allocation = df_commerce::finance_ids::AllocationId::from_array(self.id());
        let now_ms = self.now_ms();
        let pool_cap = self.config.session_pool_cap_micro_dollars;
        let transaction = self.begin().await.map_err(not_committed)?;
        let snapshot = Self::lock(
            &transaction,
            "allocate",
            json!({
                "payer": payer.hex(),
                "session": session.hex(),
                "now_ms": now_ms,
            }),
        )
        .await
        .map_err(not_committed)?;
        let key = business_key("allocation", &[payer.as_bytes(), operation.as_bytes()]);
        let applied = transaction
            .query_opt(APPLIED_ALLOCATION_SQL, &[&key.as_slice()])
            .await
            .map_err(database_error)?;
        if let Some(applied) = applied {
            let applied_session: Option<Vec<u8>> = applied.try_get(0).map_err(database_error)?;
            let applied_amount: i64 = applied.try_get(1).map_err(database_error)?;
            transaction.rollback().await.map_err(database_error)?;
            return if applied_session.as_deref() == Some(&session.as_bytes()[..])
                && u64::try_from(applied_amount) == Ok(amount_micro_dollars)
            {
                Ok(AllocateOutcome::Replayed)
            } else {
                Err(AllocateError::RequestConflict)
            };
        }
        let open = snapshot
            .get("session")
            .filter(|row| row.get("status").and_then(|status| status.as_str()) == Some("open"));
        let Some(open) = open else {
            transaction.rollback().await.map_err(database_error)?;
            return Err(AllocateError::SessionNotOpen);
        };
        let is_member: bool = transaction
            .query_one(
                "SELECT finance.allocation_member($1, $2)",
                &[&&session.as_bytes()[..], &&payer.as_bytes()[..]],
            )
            .await
            .map_err(database_error)?
            .try_get(0)
            .map_err(database_error)?;
        if !is_member {
            transaction.rollback().await.map_err(database_error)?;
            return Err(AllocateError::NotMember);
        }
        let policy = |name: &str| open.get(name).and_then(serde_json::Value::as_u64);
        let (Some(hourly), Some(threshold)) = (
            policy("hourly_ceiling_micro_dollars"),
            policy("per_request_threshold_micro_dollars"),
        ) else {
            transaction.rollback().await.map_err(database_error)?;
            return Err(AllocateError::Unavailable { sqlstate: None });
        };
        let request = AllocateRequest {
            event_id,
            entry_id,
            new_allocation,
            operation,
            payer,
            amount_micro_dollars,
            consent: Consent {
                approved_hourly_ceiling_micro_dollars: hourly,
                approved_session_ceiling_micro_dollars: policy("session_ceiling_micro_dollars"),
                approval_threshold_micro_dollars: threshold,
                terms_version: i64::from(crate::host_funding::CONSENT_TERMS_VERSION),
            },
            now_ms,
        };
        let mut parsed = parse_allocate_snapshot(&snapshot)
            .map_err(|_| AllocateError::Unavailable { sqlstate: None })?;
        parsed.session_pool_balance_micro_dollars =
            crate::service::query_session_pool_balance_micro_dollars(&transaction, session)
                .await
                .map_err(not_committed)?;
        parsed.session_pool_cap_micro_dollars = pool_cap;
        let plan = plan_allocation(&parsed, &request)
            .map_err(|refusal| not_committed(FinanceError::Funding(refusal)))?;
        Self::commit_plan(&transaction, &plan)
            .await
            .map_err(not_committed)?;
        transaction.commit().await.map_err(|error| {
            if error.as_db_error().is_some() {
                database_error(error)
            } else {
                AllocateError::Unknown { sqlstate: None }
            }
        })?;
        Ok(AllocateOutcome::Applied)
    }
}

/// The story, immersive and cinematic hourly prices of a price version's `presets` document, or
/// `None` when it does not hold all three.
fn preset_prices(document: &str) -> Result<Option<(u64, u64, u64)>, ReadError> {
    let presets: serde_json::Value =
        serde_json::from_str(document).map_err(|_| ReadError::InvalidRecord)?;
    let price = |name: &str| {
        presets
            .get(name)
            .and_then(|preset| preset.get("hourly_ceiling_micro_dollars"))
            .and_then(serde_json::Value::as_u64)
            .filter(|micro| *micro > 0)
    };
    Ok(
        match (price("story"), price("immersive"), price("cinematic")) {
            (Some(story), Some(immersive), Some(cinematic)) => Some((story, immersive, cinematic)),
            _ => None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{FundsState, funds_state};

    #[test]
    fn funds_are_low_under_the_real_ten_minute_interval_not_an_hour() {
        let hourly = 3_000_000;
        // Nine minutes at the maximum: low, not funded.
        assert_eq!(funds_state(450_000, hourly), (FundsState::Low, Some(9)));
        // Ten minutes and more: funded, even well under an hour.
        assert_eq!(funds_state(500_000, hourly), (FundsState::Funded, Some(10)));
        assert_eq!(
            funds_state(1_500_000, hourly),
            (FundsState::Funded, Some(30))
        );
        // Funding is required when the pot cannot hold the next minute (50,000 at this rate) and
        // the 100,000 reserve: 150,000.
        assert_eq!(
            funds_state(149_999, hourly),
            (FundsState::FundingRequired, Some(2))
        );
        assert_eq!(funds_state(150_000, hourly), (FundsState::Low, Some(3)));
        assert_eq!(
            funds_state(0, hourly),
            (FundsState::FundingRequired, Some(0))
        );
        assert_eq!(
            funds_state(5_000_000, 0),
            (FundsState::FundingRequired, None)
        );
    }
}
