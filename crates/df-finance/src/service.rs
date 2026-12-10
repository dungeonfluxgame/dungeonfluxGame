//! The finance service: one method per flow, each a single PostgreSQL transaction at READ
//! COMMITTED (planning/finance-ledger-research.md 11.2, 19.1). A flow takes its locks with
//! `finance.lock_flow`, decides in pure code, writes with `finance.commit_event`, and for
//! admission asks the fence and the media catalog before it commits.
//!
//! The connection's role is the caller's choice: production connects as `df_finance`, which holds
//! no table write privilege and carries its lock and statement timeouts as role defaults, so every
//! write is a definer function by construction.

use serde_json::{Value, json};
use tokio_postgres::{Client, GenericClient, IsolationLevel, Transaction};

use df_commerce::admission::AdmissionRefusal;
use df_commerce::finance_ids::{
    AllocationId, CampaignKey, EntryId, EventId, LotId, OperationKey, PayerId, PriceVersionId,
    SessionKey, TenantKey,
};
use df_commerce::funding::{TrialDecision, TrialPolicy};
use df_commerce::funding_flows::{
    AllocateRequest, Consent, FundingRefusal, OpenSession, PurchaseRequest, PurchaseSnapshot,
    SessionPolicy, TrialRequest, WithdrawRequest, WithdrawalRefusal, plan_allocation,
    plan_open_session, plan_publish_price_version, plan_purchase, plan_trial, plan_withdrawal,
};
use df_commerce::ledger::CurrencyTag;
use df_commerce::lifecycle::LifecycleRefusal;
use df_commerce::plan::FinancePlan;
use df_commerce::price_schedule::PriceVersion;
use df_commerce::settlement::SettleRefusal;

use crate::ports::{Clock, FencePort, FenceVerdict, IdSource, MediaPort, MediaVerdict, MemberPort};
use crate::wire::{
    WireError, event_json, parse_allocate_snapshot, parse_trial_snapshot, parse_withdrawal_snapshot,
};

/// The SQLSTATE the database raises when the account store refuses a trial claim in the posting
/// transaction (migration 108 of the hosted ledger).
pub const TRIAL_CLAIM_REFUSED: &str = "FN007";

/// Authoritative sum of every customer-owned credit liability bucket for payer `$1` (`bytea`, 16
/// bytes), in micro-dollars: `2110` purchased available, `2120` purchased allocated, `2130`
/// purchased reserved, `2140` purchased frozen (disputed), `2150` account-reserved (draft images),
/// `2160` held-back, `2210`/`2220`/`2230` promotional counterparts, and `2500` pending refund
/// payable.
pub const PAYER_TOTAL_LIABILITY_SQL: &str = "\
    SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint \
    FROM finance.funding_lot l \
    JOIN finance.account_key k ON k.lot_id = l.lot_id \
    JOIN finance.account_balance b ON b.key_id = k.key_id \
    WHERE l.payer_account_id = $1 \
      AND k.currency = 'USD' \
      AND k.code IN (2110, 2120, 2130, 2140, 2150, 2160, 2210, 2220, 2230, 2500)";

/// Authoritative sum of live unspent credit currently held in session `$1` (`bytea`, 16 bytes)
/// across all allocations (`2120` purchased allocated, `2130` purchased reserved, `2220`
/// promotional allocated, `2230` promotional reserved), in micro-dollars.
pub const SESSION_POOL_BALANCE_SQL: &str = "\
    SELECT coalesce(sum(b.natural_micro_dollars), 0)::bigint \
    FROM finance.allocation a \
    JOIN finance.account_key k ON k.allocation_id = a.allocation_id \
    JOIN finance.account_balance b ON b.key_id = k.key_id \
    WHERE a.session_id = $1 \
      AND k.currency = 'USD' \
      AND k.code IN (2120, 2130, 2220, 2230)";

pub(crate) async fn query_payer_liability_micro_dollars(
    client: &impl GenericClient,
    payer: PayerId,
) -> Result<u64, FinanceError> {
    let total: i64 = client
        .query_one(PAYER_TOTAL_LIABILITY_SQL, &[&&payer.as_bytes()[..]])
        .await?
        .try_get(0)?;
    u64::try_from(total).map_err(|_| bad_sql("negative payer liability balance"))
}

pub(crate) async fn query_reserved_micro_dollars(
    client: &impl GenericClient,
    payer: PayerId,
    reserved_micro_dollars_sql: Option<&str>,
) -> Result<u64, FinanceError> {
    match reserved_micro_dollars_sql {
        Some(sql) => {
            let raw: i64 = client
                .query_one(sql, &[&&payer.as_bytes()[..]])
                .await?
                .try_get(0)?;
            u64::try_from(raw).map_err(|_| bad_sql("negative reserved payer exposure"))
        }
        None => Ok(0),
    }
}

pub(crate) async fn query_session_pool_balance_micro_dollars(
    client: &impl GenericClient,
    session: SessionKey,
) -> Result<u64, FinanceError> {
    let total: i64 = client
        .query_one(SESSION_POOL_BALANCE_SQL, &[&&session.as_bytes()[..]])
        .await?
        .try_get(0)?;
    u64::try_from(total).map_err(|_| bad_sql("negative session pool balance"))
}

/// Authoritative closure-blocking ledger snapshot for payer `$1` (`bytea`, 16 bytes):
/// 1. Total live purchased credit liability across all purchased liability accounts (`2110`
///    available, `2120` allocated, `2140` frozen/disputed, `2150` account-reserved, `2160`
///    held-back, `2500` pending refund payable), in micro-dollars.
/// 2. Total active hold balances (`2130` purchased reserved, `2150` account-reserved, `2230`
///    promotional reserved), in micro-dollars.
/// 3. Whether any dispute on one of the payer's funding lots is still open.
pub const CLOSURE_MONEY_SUMMARY_SQL: &str = "\
    WITH owned AS (\
        SELECT k.code, b.natural_micro_dollars \
          FROM finance.account_balance b \
          JOIN finance.account_key k USING (key_id) \
          LEFT JOIN finance.allocation a ON a.allocation_id = k.allocation_id \
          LEFT JOIN finance.funding_lot l ON l.lot_id = k.lot_id \
         WHERE k.payer_account_id = $1 \
            OR a.payer_account_id = $1 \
            OR l.payer_account_id = $1\
    ) \
    SELECT \
        (SELECT coalesce(sum(natural_micro_dollars) \
            FILTER (WHERE code IN (2110, 2120, 2140, 2150, 2160, 2500)), 0) \
           FROM owned)::bigint, \
        (SELECT coalesce(sum(natural_micro_dollars) \
            FILTER (WHERE code IN (2130, 2150, 2230)), 0) \
           FROM owned)::bigint, \
        EXISTS (\
            SELECT 1 FROM finance.dispute d \
              JOIN finance.funding_lot l ON l.lot_id = d.lot_id \
             WHERE l.payer_account_id = $1 AND d.status = 'open'\
        )";

/// Advisory transaction lock key matching `finance.lock_flow_payer` and checkout lookup so
/// account-closure reads serialize with concurrent purchases, trials, credits, disputes, and
/// hosted checkout creation.
const PAYER_ADVISORY_LOCK_SQL: &str = "\
    SELECT pg_advisory_xact_lock(\
        hashtextextended('finance.payer:' || encode($1::bytea, 'hex'), 0)\
    )";

/// Authoritative money blockers for closing or purging a payer account
/// ([`FinanceService::closure_money_summary`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClosureMoneySummary {
    /// Live purchased credit liability across accounts `2110`, `2120`, `2140`, `2150`, `2160`,
    /// and `2500`, in micro-dollars.
    pub purchased_liability_micro_dollars: u64,
    /// Live active holds across accounts `2130`, `2150`, and `2230`, in micro-dollars.
    pub active_holds_micro_dollars: u64,
    /// Whether any dispute on one of the payer's funding lots is still open.
    pub has_open_dispute: bool,
    /// Unclosed (`replayable`) checkout exposure across hosted processors, in micro-dollars.
    pub pending_checkouts_micro_dollars: u64,
}

impl ClosureMoneySummary {
    /// Whether any live purchased liability, active hold, open dispute, or open replayable
    /// checkout blocks closing or purging the payer's account.
    pub const fn is_blocked(&self) -> bool {
        self.purchased_liability_micro_dollars > 0
            || self.active_holds_micro_dollars > 0
            || self.has_open_dispute
            || self.pending_checkouts_micro_dollars > 0
    }
}

/// A payer's trial credit lot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrialLot {
    pub granted_micro_dollars: u64,
    pub remaining_micro_dollars: u64,
}

/// What the dashboard shows of a payer's money ([`FinanceService::account_overview`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccountOverview {
    pub purchased_available_micro_dollars: u64,
    pub promotional_available_micro_dollars: u64,
    pub allocated_micro_dollars: u64,
    pub reserved_micro_dollars: u64,
    pub consumed_this_month_micro_dollars: u64,
    /// The payer's trial lot, if one was granted.
    pub trial_lot: Option<TrialLot>,
}

/// What a trial grant came to.
#[derive(Debug)]
pub enum TrialOutcome {
    /// The grant was posted.
    Granted(Committed),
    /// The ledger refused: already granted to the account or to the address's key, or trials are
    /// off.
    LedgerRefused(TrialDecision),
    /// The account refused its claim: not active, not verified at this address, or barred.
    AccountRefused,
}

/// Everything a flow can fail with. A refusal holds nothing and writes nothing.
#[derive(Debug)]
pub enum FinanceError {
    Admission(AdmissionRefusal),
    Funding(FundingRefusal),
    Withdrawal(WithdrawalRefusal),
    Settle(SettleRefusal),
    Refund(df_commerce::refund::RefundRefusal),
    Dispute(df_commerce::dispute::DisputeRefusal),
    Lifecycle(LifecycleRefusal),
    Fence(FenceVerdict),
    Media(MediaVerdict),
    /// An image-stage binding failed preflight: nothing was written.
    ImageStageBinding(crate::image_stage::BindingRefusal),
    /// The image catalog refused the stage: the admission rolls back.
    ImageStageRefusal(crate::image_stage::StageRefusal),
    /// The stored image linkage names another mapping: never repaired in place.
    ImageStageConflict,
    /// A replay found no stored image linkage: admit first, never send.
    ImageStageMissingLink,
    /// Exact retained usage exists, but its execution/economic result is not yet qualified.
    ImageStageEconomicProofPending,
    /// The image port left no answer: nothing was written.
    ImageStageUnavailable {
        /// The SQLSTATE when a database call failed, else `None`.
        sqlstate: Option<String>,
        /// The database message, never a payload.
        detail: String,
    },
    /// The image port left the linkage uncertain: replay the same operation to resolve.
    ImageStageUncertain {
        sqlstate: Option<String>,
        detail: String,
    },
    /// The admission commit failed after the linkage step: the outcome is unknown, so replay
    /// the same operation with the identical binding to resolve it; never release or resend.
    ImageStageCommitUnknown {
        sqlstate: Option<String>,
        detail: String,
    },
    /// A port could not answer in time; nothing was written.
    PortUnavailable,
    /// The reservation or attempt was settled or released by another flow first.
    Stale,
    /// The database refused the event: the allowlist, an equation, a constraint or a lock.
    Boundary {
        sqlstate: String,
        detail: String,
    },
    Wire(WireError),
    ReconciliationPeriod,
    ReconciliationSourcePeriod,
    ReconciliationOverflow,
    ReconciliationUnknownAccount(u16),
    ReconciliationUnknownReferenceKind(String),
    ReconciliationPort,
    BankImport(crate::reconcile_bank::ImportError),
    BankPayoutReferenceMissing,
    Database(tokio_postgres::Error),
}

impl From<WireError> for FinanceError {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}

impl From<tokio_postgres::Error> for FinanceError {
    fn from(error: tokio_postgres::Error) -> Self {
        match error.as_db_error() {
            Some(db) => Self::Boundary {
                sqlstate: db.code().code().to_owned(),
                detail: db.message().to_owned(),
            },
            None => Self::Database(error),
        }
    }
}

impl FinanceError {
    /// The SQLSTATE of a boundary refusal, if that is what this is.
    pub fn sqlstate(&self) -> Option<&str> {
        match self {
            Self::Boundary { sqlstate, .. } => Some(sqlstate),
            _ => None,
        }
    }

    /// A lock the flow waited for too long (`55P03`) is not a failure of the money: the caller
    /// retries the whole flow, which is idempotent by its operation id.
    pub fn is_lock_timeout(&self) -> bool {
        self.sqlstate() == Some("55P03")
    }
}

/// What a committed event reports for each entry it posted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PostedEntry {
    pub entry_id: EntryId,
    pub stream_seq: i64,
    pub entry_hash: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Committed {
    pub event_id: EventId,
    pub entries: Vec<PostedEntry>,
}

/// The tunables of the flows, with the design's defaults (25).
#[derive(Clone, Copy, Debug)]
pub struct FinanceConfig {
    pub trial: TrialPolicy,
    pub reserved_expiry_ms: i64,
    /// How long a cross-owner call (fence, media, membership) may take before the flow gives up and
    /// rolls back (19.1).
    pub port_deadline_ms: u64,
    /// Configured per-account closed-loop credit balance ceiling in micro-dollars (default pilot
    /// cap `$500.00`; always hard-clamped to `FINCEN_CLOSED_LOOP_MAX_MICRO_USD` = `$1,999.00`).
    pub account_balance_cap_micro_dollars: u64,
    /// Configured shared session-pool closed-loop balance ceiling in micro-dollars (default pilot
    /// cap `$500.00`; always hard-clamped to `FINCEN_CLOSED_LOOP_MAX_MICRO_USD` = `$1,999.00`).
    pub session_pool_cap_micro_dollars: u64,
}

impl Default for FinanceConfig {
    fn default() -> Self {
        Self {
            trial: TrialPolicy::default(),
            reserved_expiry_ms: 300_000,
            port_deadline_ms: 1_500,
            account_balance_cap_micro_dollars:
                df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
            session_pool_cap_micro_dollars:
                df_commerce::margin::DEFAULT_PILOT_BALANCE_CAP_MICRO_USD,
        }
    }
}

/// A session's funding to open, with the ids it pins.
#[derive(Clone, Copy, Debug)]
pub struct SessionOpening {
    pub session: SessionKey,
    pub tenant: TenantKey,
    pub campaign: CampaignKey,
    pub price_version: PriceVersionId,
    pub currency: CurrencyTag,
    pub policy: SessionPolicy,
}

/// A confirmed payment, as B hands it over after re-reading the processor object.
#[derive(Clone, Copy, Debug)]
pub struct PurchaseCommand<'a> {
    pub payer: PayerId,
    pub processor: &'a str,
    pub payment_ref: &'a str,
    pub currency: CurrencyTag,
    pub amount_micro_dollars: u64,
}

pub struct FinanceService<F, M, S> {
    pub(crate) client: Client,
    pub(crate) fence: F,
    pub(crate) media: M,
    pub(crate) members: S,
    pub(crate) clock: Box<dyn Clock>,
    pub(crate) ids: Box<dyn IdSource>,
    pub(crate) config: FinanceConfig,
}

pub(crate) fn bad_sql(error: &str) -> FinanceError {
    FinanceError::Wire(WireError(error.to_owned()))
}

impl<F: FencePort, M: MediaPort, S: MemberPort> FinanceService<F, M, S> {
    pub fn new(
        client: Client,
        fence: F,
        media: M,
        members: S,
        clock: Box<dyn Clock>,
        ids: Box<dyn IdSource>,
        config: FinanceConfig,
    ) -> Self {
        Self {
            client,
            fence,
            media,
            members,
            clock,
            ids,
            config,
        }
    }

    /// What the customer dashboard shows of the payer's money, read as one snapshot: the four
    /// balances, this month's consumption and the trial lot, in micro-dollars.
    pub async fn account_overview(&self, payer: PayerId) -> Result<AccountOverview, FinanceError> {
        let row = self
            .client
            .query_one(
                "WITH owned AS (SELECT k.code, b.natural_micro_dollars \
                  FROM finance.account_balance b JOIN finance.account_key k USING(key_id) \
                  LEFT JOIN finance.allocation a ON a.allocation_id = k.allocation_id \
                  WHERE k.payer_account_id = $1 OR a.payer_account_id = $1), \
                  spent AS (SELECT coalesce(sum(l.amount_micro_dollars),0)::bigint AS consumed \
                  FROM finance.journal_entry e JOIN finance.journal_line l USING(entry_id) \
                  JOIN finance.account_key k USING(key_id) \
                  LEFT JOIN finance.allocation a ON a.allocation_id = k.allocation_id \
                  WHERE (k.payer_account_id = $1 OR a.payer_account_id = $1) \
                  AND e.kind IN ('settlement','meter_charge') \
                  AND k.code IN (2110,2120,2130,2140,2210,2220,2230) \
                  AND e.effective_at_ms >= (extract(epoch FROM date_trunc('month', \
                  current_timestamp AT TIME ZONE 'UTC')) * 1000)::bigint), \
                  trial AS (SELECT l.original_micro_dollars AS granted, \
                  l.original_micro_dollars - l.consumed_micro_dollars \
                  - l.expired_micro_dollars - l.forfeited_micro_dollars AS remaining \
                  FROM finance.trial_grant t JOIN finance.funding_lot l USING(lot_id) \
                  WHERE t.account_id = $1) \
                  SELECT \
                  (SELECT coalesce(sum(natural_micro_dollars) FILTER (WHERE code = 2110),0) \
                  FROM owned)::bigint, \
                  (SELECT coalesce(sum(natural_micro_dollars) FILTER (WHERE code = 2210),0) \
                  FROM owned)::bigint, \
                  (SELECT coalesce(sum(natural_micro_dollars) \
                  FILTER (WHERE code IN (2120,2220)),0) FROM owned)::bigint, \
                  (SELECT coalesce(sum(natural_micro_dollars) \
                  FILTER (WHERE code IN (2130,2230)),0) FROM owned)::bigint, \
                  (SELECT consumed FROM spent), \
                  (SELECT granted FROM trial), (SELECT remaining FROM trial)",
                &[&&payer.as_bytes()[..]],
            )
            .await?;
        let amount = |index: usize| -> Result<u64, FinanceError> {
            let number: i64 = row.try_get(index)?;
            u64::try_from(number).map_err(|_| FinanceError::Stale)
        };
        let lot: (Option<i64>, Option<i64>) = (row.try_get(5)?, row.try_get(6)?);
        let trial_lot = match lot {
            (Some(granted), Some(remaining)) => Some(TrialLot {
                granted_micro_dollars: u64::try_from(granted).map_err(|_| FinanceError::Stale)?,
                remaining_micro_dollars: u64::try_from(remaining)
                    .map_err(|_| FinanceError::Stale)?,
            }),
            _ => None,
        };
        Ok(AccountOverview {
            purchased_available_micro_dollars: amount(0)?,
            promotional_available_micro_dollars: amount(1)?,
            allocated_micro_dollars: amount(2)?,
            reserved_micro_dollars: amount(3)?,
            consumed_this_month_micro_dollars: amount(4)?,
            trial_lot,
        })
    }

    /// Reads all closure-blocking money state for `payer` in a single transaction serialized on
    /// `finance.payer:<hex>`: purchased liability (`2110`, `2120`, `2140`, `2150`, `2160`,
    /// `2500`), active holds (`2130`, `2150`, `2230`), and open disputes.
    pub async fn closure_money_summary(
        &mut self,
        payer: PayerId,
    ) -> Result<ClosureMoneySummary, FinanceError> {
        self.closure_money_summary_with_pending_checkouts(payer, None)
            .await
    }

    /// Like [`Self::closure_money_summary`], and also evaluates an optional caller-supplied
    /// pending-checkouts query (`$1` = payer `bytea`, returning micro-dollars `bigint`) inside
    /// the same `finance.payer:<hex>`-locked transaction.
    pub async fn closure_money_summary_with_pending_checkouts(
        &mut self,
        payer: PayerId,
        pending_checkouts_sql: Option<&str>,
    ) -> Result<ClosureMoneySummary, FinanceError> {
        let transaction = self.begin().await?;
        let payer_bytes = &payer.as_bytes()[..];
        transaction
            .execute(PAYER_ADVISORY_LOCK_SQL, &[&payer_bytes])
            .await?;
        let row = transaction
            .query_one(CLOSURE_MONEY_SUMMARY_SQL, &[&payer_bytes])
            .await?;
        let purchased: i64 = row.try_get(0)?;
        let holds: i64 = row.try_get(1)?;
        let has_open_dispute: bool = row.try_get(2)?;
        let purchased_liability_micro_dollars =
            u64::try_from(purchased).map_err(|_| FinanceError::Stale)?;
        let active_holds_micro_dollars = u64::try_from(holds).map_err(|_| FinanceError::Stale)?;
        let pending_checkouts_micro_dollars =
            query_reserved_micro_dollars(&transaction, payer, pending_checkouts_sql).await?;
        transaction.commit().await?;
        Ok(ClosureMoneySummary {
            purchased_liability_micro_dollars,
            active_holds_micro_dollars,
            has_open_dispute,
            pending_checkouts_micro_dollars,
        })
    }

    /// The underlying connection, for reads by tests and the dev view.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// The same injected clock used by financial transactions and their typed admission ports.
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    pub(crate) fn id(&self) -> [u8; 16] {
        self.ids.next_id()
    }

    pub(crate) async fn begin(&mut self) -> Result<Transaction<'_>, FinanceError> {
        Self::start(&mut self.client).await
    }

    /// Starts a READ COMMITTED transaction on `client` alone, so the caller can keep using the
    /// service's ports while it is open.
    pub(crate) async fn start(client: &mut Client) -> Result<Transaction<'_>, FinanceError> {
        Ok(client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()
            .await?)
    }

    pub(crate) async fn lock(
        transaction: &Transaction<'_>,
        flow: &str,
        args: Value,
    ) -> Result<Value, FinanceError> {
        let text = args.to_string();
        let row = transaction
            .query_one(
                "SELECT finance.lock_flow($1, $2::text::jsonb)::text",
                &[&flow, &text],
            )
            .await?;
        let document: String = row.get(0);
        serde_json::from_str(&document).map_err(|error| bad_sql(&error.to_string()))
    }

    pub(crate) async fn commit_plan(
        transaction: &Transaction<'_>,
        plan: &FinancePlan,
    ) -> Result<Committed, FinanceError> {
        let text = event_json(plan).to_string();
        let row = transaction
            .query_one(
                "SELECT finance.commit_event($1::text::jsonb)::text",
                &[&text],
            )
            .await?;
        let document: String = row.get(0);
        let result: Value =
            serde_json::from_str(&document).map_err(|error| bad_sql(&error.to_string()))?;
        Self::committed(plan, &result)
    }

    /// What `finance.commit_event` answered for `plan`: its entries with their chain positions.
    pub(crate) fn committed(plan: &FinancePlan, result: &Value) -> Result<Committed, FinanceError> {
        let entries = result
            .get("entries")
            .and_then(Value::as_array)
            .ok_or_else(|| bad_sql("no entries in the result"))?
            .iter()
            .map(|entry| {
                let id = entry
                    .get("entry_id")
                    .and_then(Value::as_str)
                    .and_then(EntryId::from_hex)
                    .ok_or_else(|| bad_sql("entry id"))?;
                let hash = entry
                    .get("entry_hash")
                    .and_then(Value::as_str)
                    .and_then(df_commerce::finance_ids::unhex)
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or_else(|| bad_sql("entry hash"))?;
                Ok(PostedEntry {
                    entry_id: id,
                    stream_seq: entry.get("stream_seq").and_then(Value::as_i64).unwrap_or(0),
                    entry_hash: hash,
                })
            })
            .collect::<Result<Vec<_>, FinanceError>>()?;
        Ok(Committed {
            event_id: plan.event_id,
            entries,
        })
    }

    /// Runs one locked flow: takes `flow`'s locks, lets `decide` turn the snapshot into a plan (or
    /// into nothing, which rolls back), commits the plan.
    pub(crate) async fn run_flow(
        &mut self,
        flow: &str,
        args: Value,
        decide: impl FnOnce(&Value) -> Result<Option<FinancePlan>, FinanceError>,
    ) -> Result<Option<Committed>, FinanceError> {
        let transaction = self.begin().await?;
        let snapshot = Self::lock(&transaction, flow, args).await?;
        let Some(plan) = decide(&snapshot)? else {
            transaction.rollback().await?;
            return Ok(None);
        };
        let committed = Self::commit_plan(&transaction, &plan).await?;
        transaction.commit().await?;
        Ok(Some(committed))
    }

    /// Commits a caller-built plan as one event (event-only flows and the tests' raw plans).
    pub async fn record_event(&mut self, plan: &FinancePlan) -> Result<Committed, FinanceError> {
        let transaction = self.begin().await?;
        let locked = Self::guard_recorded_stage_plan(&transaction, plan).await?;
        let committed = Self::commit_plan(&transaction, plan).await?;
        Self::recheck_recorded_stage_plan(&transaction, &locked).await?;
        transaction.commit().await?;
        Ok(committed)
    }

    /// Publishes an immutable price version (9.1).
    pub async fn publish_price_version(
        &mut self,
        version: &PriceVersion,
    ) -> Result<Committed, FinanceError> {
        let plan = plan_publish_price_version(
            EventId::from_array(self.id()),
            version,
            self.clock.now_ms(),
        );
        self.record_event(&plan).await
    }

    /// Opens a session's funding and pins its price version (8.1).
    pub async fn open_session(
        &mut self,
        opening: SessionOpening,
    ) -> Result<Committed, FinanceError> {
        let plan = plan_open_session(OpenSession {
            event_id: EventId::from_array(self.id()),
            session: opening.session,
            tenant: opening.tenant,
            campaign: opening.campaign,
            price_version: opening.price_version,
            currency: opening.currency,
            policy: opening.policy,
            now_ms: self.clock.now_ms(),
        })
        .map_err(FinanceError::Funding)?;
        self.record_event(&plan).await
    }

    /// 7.4: the trial grant, the only way to post one. The payer is an account in the same
    /// database. The database admits the account in the posting transaction itself: the
    /// `trial_grant` insert runs the account store's claim (which must find the account active,
    /// verified at the address `email_grant_key` names and not barred) and refuses the whole
    /// posting with [`TRIAL_CLAIM_REFUSED`] otherwise, so the claim and the ledger rows commit or
    /// roll back together whoever posts. The outcome says which rule refused when it did not
    /// grant.
    pub async fn grant_trial_decision(
        &mut self,
        payer: PayerId,
        email_grant_key: [u8; 32],
        currency: CurrencyTag,
    ) -> Result<TrialOutcome, FinanceError> {
        self.grant_trial_decision_with_reserved_query(payer, email_grant_key, currency, None)
            .await
    }

    /// Same as [`Self::grant_trial_decision`], additionally querying `reserved_micro_dollars_sql`
    /// (taking `$1` = 16-byte payer id, returning `bigint` micro-dollars of reserved headroom such
    /// as unclosed checkout receipts) inside the same payer-locked transaction before enforcing
    /// the closed-loop per-account balance cap.
    pub async fn grant_trial_decision_with_reserved_query(
        &mut self,
        payer: PayerId,
        email_grant_key: [u8; 32],
        currency: CurrencyTag,
        reserved_micro_dollars_sql: Option<&str>,
    ) -> Result<TrialOutcome, FinanceError> {
        let request = TrialRequest {
            event_id: EventId::from_array(self.id()),
            lot: LotId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            payer,
            email_grant_key,
            currency,
            policy: self.config.trial,
            now_ms: self.clock.now_ms(),
        };
        let balance_cap = self.config.account_balance_cap_micro_dollars;
        let args = json!({
            "payer": payer.hex(),
            "email_grant_key": df_commerce::finance_ids::hex(&email_grant_key),
        });
        let transaction = self.begin().await?;
        let snapshot = Self::lock(&transaction, "trial", args).await?;
        let mut parsed = parse_trial_snapshot(&snapshot);
        let current_liability = query_payer_liability_micro_dollars(&transaction, payer).await?;
        let reserved =
            query_reserved_micro_dollars(&transaction, payer, reserved_micro_dollars_sql).await?;
        parsed.current_balance_micro_dollars = current_liability.saturating_add(reserved);
        parsed.balance_cap_micro_dollars = balance_cap;
        let plan = match plan_trial(parsed, request) {
            Ok(plan) => plan,
            Err(FundingRefusal::Trial(decision)) => {
                transaction.rollback().await?;
                return Ok(TrialOutcome::LedgerRefused(decision));
            }
            Err(refusal) => {
                transaction.rollback().await?;
                return Err(FinanceError::Funding(refusal));
            }
        };
        match Self::commit_plan(&transaction, &plan).await {
            Ok(committed) => {
                transaction.commit().await?;
                Ok(TrialOutcome::Granted(committed))
            }
            Err(error) if error.sqlstate() == Some(TRIAL_CLAIM_REFUSED) => {
                let _ = transaction.rollback().await;
                Ok(TrialOutcome::AccountRefused)
            }
            Err(error) => Err(error),
        }
    }

    /// [`Self::grant_trial_decision`] reduced to whether a grant was posted. Test support only
    /// (feature `test-support`): product code uses the decision, which says who refused.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn grant_trial_to_account(
        &mut self,
        payer: PayerId,
        email_grant_key: [u8; 32],
        currency: CurrencyTag,
    ) -> Result<Option<Committed>, FinanceError> {
        Ok(
            match self
                .grant_trial_decision(payer, email_grant_key, currency)
                .await?
            {
                TrialOutcome::Granted(committed) => Some(committed),
                TrialOutcome::LedgerRefused(_) | TrialOutcome::AccountRefused => None,
            },
        )
    }

    /// 7.3: a purchase confirmed by an authoritative processor state. `Ok(None)` for a payment
    /// already applied (PAY-02). Refuses any new credit that would push the payer's authoritative
    /// total liability balance over the configured closed-loop cap (always clamped below
    /// `$2,000.00`).
    pub async fn apply_purchase(
        &mut self,
        command: PurchaseCommand<'_>,
    ) -> Result<Option<Committed>, FinanceError> {
        let request = PurchaseRequest {
            event_id: EventId::from_array(self.id()),
            lot: LotId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            payer: command.payer,
            processor: command.processor.to_owned(),
            payment_ref: command.payment_ref.to_owned(),
            charge_ref: None,
            currency: command.currency,
            amount_micro_dollars: command.amount_micro_dollars,
            now_ms: self.clock.now_ms(),
        };
        let balance_cap = self.config.account_balance_cap_micro_dollars;
        let args = json!({
            "payer": command.payer.hex(),
            "processor": command.processor,
            "payment_ref": command.payment_ref,
        });
        let transaction = self.begin().await?;
        let snapshot = Self::lock(&transaction, "purchase", args).await?;
        let present = |key: &str| snapshot.get(key).is_some_and(|value| !value.is_null());
        let current_balance_micro_dollars =
            query_payer_liability_micro_dollars(&transaction, command.payer).await?;
        let state = PurchaseSnapshot {
            payer_exists: present("payer"),
            payment_state_exists: present("payment_state"),
            current_balance_micro_dollars,
            balance_cap_micro_dollars: balance_cap,
        };
        let plan = match plan_purchase(state, &request) {
            Ok(plan) => plan,
            Err(FundingRefusal::AlreadyApplied) => {
                transaction.rollback().await?;
                return Ok(None);
            }
            Err(refusal) => return Err(FinanceError::Funding(refusal)),
        };
        let committed = Self::commit_plan(&transaction, &plan).await?;
        transaction.commit().await?;
        Ok(Some(committed))
    }

    /// 8.2: moves credit into the session allocation, enforcing the closed-loop session-pool
    /// balance ceiling under the session-serialized lock.
    pub async fn allocate(
        &mut self,
        payer: PayerId,
        session: SessionKey,
        operation: OperationKey,
        amount_micro_dollars: u64,
        consent: Consent,
    ) -> Result<Committed, FinanceError> {
        let request = AllocateRequest {
            event_id: EventId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            new_allocation: AllocationId::from_array(self.id()),
            operation,
            payer,
            amount_micro_dollars,
            consent,
            now_ms: self.clock.now_ms(),
        };
        let pool_cap = self.config.session_pool_cap_micro_dollars;
        let args = json!({
            "payer": payer.hex(),
            "session": session.hex(),
            "now_ms": request.now_ms,
        });
        let transaction = self.begin().await?;
        let snapshot = Self::lock(&transaction, "allocate", args).await?;
        let mut parsed = parse_allocate_snapshot(&snapshot)?;
        parsed.session_pool_balance_micro_dollars =
            query_session_pool_balance_micro_dollars(&transaction, session).await?;
        parsed.session_pool_cap_micro_dollars = pool_cap;
        let plan = plan_allocation(&parsed, &request).map_err(FinanceError::Funding)?;
        let committed = Self::commit_plan(&transaction, &plan).await?;
        transaction.commit().await?;
        Ok(committed)
    }

    /// 5.5: release the payer's unreserved allocation; admitted holds remain in their reservation.
    pub async fn withdraw_allocation(
        &mut self,
        payer: PayerId,
        session: SessionKey,
        operation: OperationKey,
    ) -> Result<Option<Committed>, FinanceError> {
        let request = WithdrawRequest {
            event_id: EventId::from_array(self.id()),
            entry_id: EntryId::from_array(self.id()),
            operation,
            now_ms: self.clock.now_ms(),
        };
        let args = json!({
            "payer": payer.hex(),
            "session": session.hex(),
            "operation": operation.hex(),
        });
        self.run_flow("withdrawal", args, |snapshot| {
            plan_withdrawal(&parse_withdrawal_snapshot(snapshot)?, &request)
                .map_err(FinanceError::Withdrawal)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closure_money_summary_sql_checks_all_purchased_liability_and_hold_accounts() {
        for code in ["2110", "2120", "2140", "2150", "2160", "2500"] {
            assert!(
                CLOSURE_MONEY_SUMMARY_SQL.contains(code),
                "closure summary SQL must include purchased liability account {code}"
            );
        }
        for code in ["2130", "2150", "2230"] {
            assert!(
                CLOSURE_MONEY_SUMMARY_SQL.contains(code),
                "closure summary SQL must include active hold account {code}"
            );
        }
        assert!(CLOSURE_MONEY_SUMMARY_SQL.contains("finance.funding_lot"));
        assert!(CLOSURE_MONEY_SUMMARY_SQL.contains("finance.dispute"));
        assert!(PAYER_ADVISORY_LOCK_SQL.contains("pg_advisory_xact_lock"));
        assert!(PAYER_ADVISORY_LOCK_SQL.contains("finance.payer:"));
    }

    #[test]
    fn closure_money_summary_blocks_on_any_liability_hold_dispute_or_open_checkout() {
        let empty = ClosureMoneySummary::default();
        assert!(!empty.is_blocked());

        assert!(
            ClosureMoneySummary {
                purchased_liability_micro_dollars: 1,
                ..empty
            }
            .is_blocked()
        );
        assert!(
            ClosureMoneySummary {
                active_holds_micro_dollars: 1,
                ..empty
            }
            .is_blocked()
        );
        assert!(
            ClosureMoneySummary {
                has_open_dispute: true,
                ..empty
            }
            .is_blocked()
        );
        assert!(
            ClosureMoneySummary {
                pending_checkouts_micro_dollars: 5_000_000,
                ..empty
            }
            .is_blocked()
        );
    }
}
