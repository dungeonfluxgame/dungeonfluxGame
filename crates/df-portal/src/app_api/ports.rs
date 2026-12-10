//! The ports `app_api` calls, each owned by the consumer (this module) and implemented by the
//! system that owns the data: finance (F), the processor checkout (B), campaigns (S1), operator
//! grants and audit (B round 3) and the upload review queue (O2). `fakes` holds a faithful
//! in-memory implementation of each for tests and the preview.
//!
//! Customer reads return the customer-safe wire views directly: those types have no field for a
//! table fee, a multiplier or a provider price (decision 26), so a port cannot leak one. Only the
//! operator methods return the full breakdown.

use std::future::Future;

use df_account_app::wire::InstantRange;
use df_account_app::{
    api::ProviderSwitch,
    wire::{
        AccountReviewView, AccountStats, ActionOutcome, ApiError, AssetKind, AssetsView,
        AuditAction, AuditRow, CheckoutCreated, CheckoutView, ClosureBlocker, CreditOffers,
        DisputeRow, EmailPreferences, ErrorCode, ExportStatus, FundingView, LedgerEntry,
        OperatorCapability, OverviewView, PacePreset, PlaySessionsView, ProviderRow,
        ReconciliationView, RefundableLot, Refusal, ReviewDecision, ReviewItem, StatementFilter,
        StatementsView, TableAction, TableDetailView, TableHealth, TableListView,
    },
    wire_campaign::{
        CampaignDraft, CampaignOverview, CampaignSettingsView, DashboardView, FundingState,
        HostCreditView, InvitationCreated, InvitationKind, InvitePreview, JoinRequested,
        LauncherSettings, LauncherSettingsView, LobbyView, PlacementKind, PlacementView,
        PolicyDenial, Reason, StartView,
    },
};
use df_customer::{
    DataQuota, ExportCampaignExcerpt, ExportCharacter, ExportPage, ExportPageRequest, ExportUpload,
};
use df_types::{AccountId, CampaignId, CheckoutId, OperationId, SessionId};

/// Why a port call did not produce its value. Maps one to one onto the API envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortError {
    /// Missing, or someone else's: the same answer for both.
    NotFound,
    Forbidden,
    Throttled,
    /// Nothing changed; trying again later is safe.
    Unavailable,
    Busy,
    /// A change may or may not have happened.
    UnknownOutcome,
    /// A field was refused.
    Refused(Refusal),
    /// A campaign request was refused for one of S1's closed reasons.
    Because(ErrorCode, Reason),
}

impl PortError {
    pub const fn api_error(self) -> ApiError {
        match self {
            Self::NotFound => ApiError::of(ErrorCode::NotFound),
            Self::Forbidden => ApiError::of(ErrorCode::Forbidden),
            Self::Throttled => ApiError::of(ErrorCode::Throttled),
            Self::Unavailable => ApiError::of(ErrorCode::Unavailable),
            Self::Busy => ApiError::of(ErrorCode::Busy),
            Self::UnknownOutcome => ApiError::of(ErrorCode::UnknownOutcome),
            Self::Refused(refusal) => ApiError::refused(refusal),
            Self::Because(code, reason) => ApiError::because(code, reason),
        }
    }
}

impl PortError {
    /// Only the host (or a co-host allowed to start sessions) can change the table.
    pub const NOT_MANAGER: Self = Self::Because(ErrorCode::Forbidden, Reason::NotManager);
    /// The host's credit does not cover opening the table.
    pub const NOT_FUNDED: Self = Self::Because(ErrorCode::Forbidden, Reason::NotFunded);
    /// The table's state is not one this action applies to.
    pub const NOT_OPENABLE: Self = Self::Because(ErrorCode::StaleForm, Reason::NotOpenable);
    /// Another change to the table is in progress.
    pub const INTENT_OPEN: Self = Self::Because(ErrorCode::StaleForm, Reason::IntentOpen);
    /// The revision the action was offered under is no longer the table's.
    pub const STALE_REVISION: Self = Self::Because(ErrorCode::StaleForm, Reason::StaleRevision);
    /// The operation id was used for another actor, action or basis revision.
    pub const OPERATION_REUSED: Self = Self::Because(ErrorCode::StaleForm, Reason::OperationReused);

    /// The refusal for the reason `df_campaign_wire::table::offer` gave no action.
    pub const fn from_denial(denial: PolicyDenial) -> Self {
        match denial {
            PolicyDenial::NotManager => Self::NOT_MANAGER,
            PolicyDenial::IntentOpen => Self::INTENT_OPEN,
            PolicyDenial::Funding => Self::NOT_FUNDED,
            PolicyDenial::NotOpenable => Self::NOT_OPENABLE,
        }
    }
}

pub type PortResult<T> = Result<T, PortError>;

/// Which account review rows the operator's list reads (#1974): every account's, not only the
/// recent ones, filtered and paged by the finance owner.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AccountReviewSearch {
    /// Only this account's rows.
    pub account: Option<AccountId>,
    /// Only the row of this processor refund (`<payment>:<refund id>`, exact).
    pub refund_ref: Option<String>,
    /// Resolved rows too, not only open ones.
    pub include_resolved: bool,
    /// Continue after this row: its `(raised_at_ms, processor, refund_ref)`.
    pub after: Option<(u64, String, String)>,
    /// At most this many rows (the finance owner caps it).
    pub limit: u32,
}

/// A campaign the caller can see, with what funding needs to know about it (S1 owns membership,
/// F owns the money).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundingTarget {
    pub campaign: CampaignId,
    pub name: String,
    /// Only the host chooses the table's pace.
    pub can_choose_pace: bool,
    /// The open lobby or running session whose pot the caller can add to.
    pub live_session: Option<SessionId>,
}

/// The signed-in person as the campaign directory needs to know them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub account: AccountId,
    pub display_name: String,
    pub is_verified: bool,
}

/// A host's one live table: the campaign, its non-ended session and whether play has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostedTable {
    pub campaign: CampaignId,
    pub session: SessionId,
    /// `true` once the table is past its lobby; a started table is never closed or replaced.
    pub has_started: bool,
}

/// What a Play now replacement is bound to: the campaign it made and, once opened, its lobby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacementBinding {
    /// The campaign the replacement created; its retry opens this campaign, never another.
    pub campaign: CampaignId,
    /// The lobby the replacement recorded as opened.
    pub opened: Option<SessionId>,
    /// Whether the campaign has ever had a session; with no `opened` record it means the
    /// replacement stopped after opening its lobby, and it never opens a second one.
    pub had_session: bool,
}

/// The finance owner's headline numbers for the operator console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FinanceSummary {
    pub customer_liability_micro_dollars: u64,
    pub open_disputes: u64,
    pub reconciliation_differences: u64,
    pub providers_degraded: u64,
}

/// Who is acting, why, and under which idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorAct {
    pub operator: AccountId,
    pub reason: String,
    pub operation: OperationId,
}

/// What an earlier `allocate` with the same operation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocationReplay {
    /// No request with this operation was applied.
    NotApplied,
    /// The same request (table and amount) was applied: answer as it was answered.
    Same,
    /// The operation was applied for another table or amount.
    Different,
}

/// Finance (F): balances, the trial, funding, statements and the operator ledger.
/// The account service's money check (`df_customer::MoneyHold`) over a finance port: an account
/// holds money while the finance port names any closure blocker (`planning/admin-controls.md`
/// section 6). One adapter for the hosted finance and the fake.
pub struct FinanceMoneyHold<F>(pub F);

impl<F: FinancePort> df_customer::MoneyHold for FinanceMoneyHold<F> {
    fn holds_money(
        &self,
        account: AccountId,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<bool, df_customer::StoreError>> + Send + '_>>
    {
        Box::pin(async move {
            self.0
                .closure_blockers(account)
                .await
                .map(|blockers| !blockers.is_empty())
                .map_err(|_| df_customer::StoreError::Unavailable)
        })
    }
}

pub trait FinancePort: Send + Sync + 'static {
    /// Durably cancels a host's unstarted lobby, then returns its unreserved credit.
    fn cancel_host_lobby(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// Whether a session's optional host-credit agreement is ready, without exposing its wallet.
    /// Other funding models remain the campaign owner's admission responsibility.
    fn host_credit_readiness(
        &self,
        _session: SessionId,
    ) -> impl Future<Output = PortResult<Option<bool>>> + Send {
        async { Ok(None) }
    }

    /// Only the current host sees their own credit and a versioned customer price.
    fn host_credit(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> impl Future<Output = PortResult<Option<HostCreditView>>> + Send;

    /// Records explicit consent without allocating credit. The session's host is rechecked.
    fn consent_host_credit(
        &self,
        account: AccountId,
        session: SessionId,
        request: df_account_app::wire_campaign::HostConsentRequest,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// The five balances and the trial. A verified account's trial is granted once, on the first
    /// call after verification, and never again (TODO(F): the verification hook posts it).
    fn overview(
        &self,
        account: AccountId,
        is_verified: bool,
    ) -> impl Future<Output = PortResult<OverviewView>> + Send;

    fn funding(
        &self,
        account: AccountId,
        targets: &[FundingTarget],
    ) -> impl Future<Output = PortResult<FundingView>> + Send;

    fn set_pace(
        &self,
        account: AccountId,
        campaign: CampaignId,
        preset: PacePreset,
        custom_ceiling_cents_per_hour: Option<u32>,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// Moves `amount_cents` of the caller's own credit into a session's pot.
    fn allocate(
        &self,
        account: AccountId,
        session: SessionId,
        amount_cents: u32,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    fn statements(
        &self,
        account: AccountId,
        cursor: Option<&str>,
    ) -> impl Future<Output = PortResult<StatementsView>> + Send;

    /// Whether `allocate` already applied a request with this operation, read before the table is
    /// checked so a retry after a lost answer is answered as the first was (`Same`), a changed
    /// request under the operation is refused (`Different`), and anything else is `NotApplied`.
    /// The default knows of none.
    fn allocation_replay(
        &self,
        _account: AccountId,
        _session: SessionId,
        _operation: OperationId,
        _amount_cents: u32,
    ) -> impl Future<Output = PortResult<AllocationReplay>> + Send {
        async { Ok(AllocationReplay::NotApplied) }
    }

    /// Statements with a direction filter and the union of instant ranges (empty: every line);
    /// the totals, the per-month summary and per-campaign spend cover exactly the lines in those
    /// ranges, not just the page. The ranges are the exact UTC instants of the local days the
    /// person chose (see `InstantRange`), so an adapter bounds by them and never widens them.
    fn statements_filtered(
        &self,
        account: AccountId,
        filter: StatementFilter,
        ranges: &[InstantRange],
        cursor: Option<&str>,
    ) -> impl Future<Output = PortResult<StatementsView>> + Send;

    /// Money parts of the dashboard stats; the handler fills play, campaign and asset counts
    /// from their own ports.
    fn account_stats(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> impl Future<Output = PortResult<AccountStats>> + Send;

    /// Lifetime top-ups, lifetime spend and the last money activity, for the operator list.
    fn operator_account_totals(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<(u64, u64, Option<u64>)>> + Send;

    /// What the money side requires before the account can close.
    fn closure_blockers(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<Vec<ClosureBlocker>>> + Send;

    fn operator_summary(&self) -> impl Future<Output = PortResult<FinanceSummary>> + Send;

    fn operator_balance(&self, account: AccountId) -> impl Future<Output = PortResult<u64>> + Send;

    /// The full journal and the lots a refund can draw on.
    fn operator_ledger(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<(Vec<LedgerEntry>, Vec<RefundableLot>)>> + Send;

    /// A refund of at most the lot's refundable amount.
    fn refund(
        &self,
        act: OperatorAct,
        account: AccountId,
        lot_id: &str,
        amount_cents: u32,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;

    /// A promotional-class credit with no cash value.
    fn goodwill_credit(
        &self,
        act: OperatorAct,
        account: AccountId,
        amount_cents: u32,
        support_case: &str,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;

    fn disputes(&self) -> impl Future<Output = PortResult<Vec<DisputeRow>>> + Send;

    /// The account review rows a search names, oldest first (#1974). Unavailable until the
    /// finance owner implements it.
    fn account_reviews(
        &self,
        _search: AccountReviewSearch,
    ) -> impl Future<Output = PortResult<Vec<AccountReviewView>>> + Send {
        async { Err(PortError::Unavailable) }
    }

    fn dispute_evidence(
        &self,
        act: OperatorAct,
        dispute_id: &str,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;

    fn reconciliation(&self) -> impl Future<Output = PortResult<ReconciliationView>> + Send;

    /// Providers with the full breakdown: operators only.
    fn providers(&self) -> impl Future<Output = PortResult<Vec<ProviderRow>>> + Send;

    fn switch_provider(
        &self,
        act: OperatorAct,
        provider_id: &str,
        switch: ProviderSwitch,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;
}

/// The portal's owned boundary for buying credit: a processor's hosted checkout (B). Creating a
/// checkout never credits; only verified processor evidence does (a signed webhook, or for PayPal
/// the
/// return handler's server-side capture), and `status` only reports what that evidence recorded.
/// The hosted composition implements it with private Stripe and PayPal adapters chosen by
/// configuration; `FakeCheckout` implements it for tests and the preview. Replaying an issued
/// operation id returns the stored checkout.
pub trait CheckoutPort: Send + Sync + 'static {
    /// The amounts offered and whether checkouts run in the processor's test mode; the amount
    /// bounds are what `create` accepts. While the effective published price version is a proposed
    /// pilot (not approved), `methods` is empty: checkout is unavailable and the account app says
    /// so.
    fn offers(&self) -> CreditOffers;

    /// Starts the checkout `operation` names for `amount_cents` with the offered `method` the
    /// customer chose (`None` only when exactly one is offered), or returns the one it already
    /// started (never a second charge, never new quota). `Forbidden` when the operation was
    /// started for another amount or the amount is outside the offered bounds, `Busy` while the
    /// same operation is being dispatched or lost a race to another processor (retry), `Throttled`
    /// at the account's creation limit, `Refused(CheckoutEnded)` when the attempt is over (its page
    /// expired, was closed or paid, or was never issued and its window passed; start again with a
    /// fresh operation) and `UnknownOutcome` when the processor's answer is unknown (retry replays
    /// it). A request with no receipt yet is `Forbidden` while the effective published price
    /// version is a proposed pilot; a request that already has a receipt, even one whose payment
    /// page was never stored, is still replayed or recovered.
    fn create(
        &self,
        account: AccountId,
        amount_cents: u32,
        operation: OperationId,
        method: Option<&str>,
    ) -> impl Future<Output = PortResult<CheckoutCreated>> + Send;

    /// Another account's checkout is `NotFound`, the same as a missing one.
    fn status(
        &self,
        account: AccountId,
        checkout: CheckoutId,
    ) -> impl Future<Output = PortResult<CheckoutView>> + Send;
}

/// How far a session has got, as the table page needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TablePhase {
    /// Open for members to gather; the table needs the host's lobby reservation.
    Lobby,
    /// The host has asked to start; run funding is being settled.
    Preparing,
    /// The story is running.
    Playing,
    Ended,
}

impl TablePhase {
    /// Whether opening the table needs the host's funding (`planning/hosted-placement.md` 2.5).
    pub const fn needs_funding(self) -> bool {
        matches!(self, Self::Lobby | Self::Preparing)
    }

    /// Whether the session is past its lobby and not over.
    pub const fn has_started(self) -> bool {
        matches!(self, Self::Preparing | Self::Playing)
    }
}

/// What a session's page needs besides the table: the campaign's name, how far the session has got
/// and what this person may do now. The placement port reads it once, in the same step as the
/// table, so one reply never mixes two moments' authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableScope {
    /// The session's campaign: the game launcher loads and saves its settings by it.
    pub campaign: CampaignId,
    pub campaign_name: String,
    pub phase: TablePhase,
    /// Current authority: the host, or a co-host delegated to start and pause sessions.
    pub can_manage: bool,
    pub poll_seconds: u32,
}

/// The links a table has once it is up. Each carries a credential; `Debug` prints none of them.
#[derive(Clone, PartialEq, Eq)]
pub struct TableLinks {
    /// The television link, a `display_boot` credential: `Some` only when the port found the
    /// caller able to manage the table when it made the link.
    pub display_url: Option<String>,
    /// The phones' join link, the same for everyone at the table while the room stands.
    pub join_url: String,
    pub room_code: String,
}

impl std::fmt::Debug for TableLinks {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TableLinks")
            .field("display_url", &"<redacted>")
            .field("join_url", &"<redacted>")
            .field("room_code", &"<redacted>")
            .finish()
    }
}

/// One read of a table from its placement owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSnapshot {
    /// The table's compare-and-set revision, globally unique and monotonic; an action is applied
    /// only against the revision it was offered under.
    pub revision: u64,
    pub table: PlacementView,
    pub start: StartView,
    pub funding: FundingState,
    /// The session's name, phase and the caller's current authority, read with the table.
    pub scope: TableScope,
    pub change_in_progress: bool,
    /// The placement is a preview's scripted start rather than a real one.
    pub is_simulated: bool,
    /// Whether this deployment can place a table at all.
    pub placement_available: bool,
    /// The placement waits for the page to say it drew a step (`TablePlacement::acknowledge`):
    /// true exactly when `TablePlacement::observes_display` is.
    pub reports_seen: bool,
    /// `Some` only in `Ready` and `Unresponsive`.
    pub links: Option<TableLinks>,
}

/// Placing a session's table (R1, A1) and reporting what it is doing. The contract every
/// implementation meets, the fake included:
///
/// - `table` is read-only, authorised by membership and a fresh read every time (never a cached
///   snapshot); links are made for each read, except the join link, which is the same while the
///   room stands.
/// - An action reads the caller's authority and the host's funding **inside the step that decides
///   it** and authorises first, a replay included (a non-member is `NotFound`, a person who
///   cannot manage the table now `Because(Forbidden, NotManager)`, whatever they did before).
///   Then it answers a retry of an operation it already applied (same operation, actor, action
///   and basis revision) with the table as it is now, then checks the revision
///   (`StaleRevision`), then `df_campaign_wire::table::offer` and applies the change, bumps the
///   revision and stores the receipt `(session, operation) -> (actor, action, basis revision)`
///   in that one step under a per-session lock. The same operation with another actor, action or
///   basis is `OperationReused`. After a receipt is evicted its basis revision is stale, so
///   nothing changes.
/// - A revision names one state of one session: it never repeats, and it moves whenever what the
///   table shows changes, including when the session ends through the campaign. A durable
///   implementation enforces that with its own durable session and operation state, across
///   restarts and instances.
/// - The snapshot carries the scope (name, phase, authority) read in the same step as the table:
///   one reply is never built from two moments' authority.
pub trait TablePlacement: Send + Sync + 'static {
    /// The table as it is now, with the caller's authority and the host's funding read in the same
    /// step. Read-only: it changes nothing and counts nobody as having seen a step. A non-member
    /// is `NotFound`. A snapshot with links (`Ready`, `Unresponsive`) carries a television link
    /// only when the caller can manage the table now.
    fn table(
        &self,
        who: &Actor,
        session: SessionId,
    ) -> impl Future<Output = PortResult<TableSnapshot>> + Send;

    /// Opens the table (`PlacementAction::OpenTable`) as `operation`, decided against `revision`
    /// the caller saw. Answers the table after the change, or, for a retry of an operation it
    /// already applied, the table as it is now. Refusals: `NotFound` (non-member), `NotManager`,
    /// `StaleRevision`, `OperationReused`, and whatever `offer` denies (`NotFunded`,
    /// `NotOpenable`, `IntentOpen`). The contract on the trait applies in full.
    fn open_table(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
    ) -> impl Future<Output = PortResult<TableSnapshot>> + Send;

    /// Restarts the table (`PlacementAction::RestartTable`) after a failure or a stop that can be
    /// restarted, under the same rules and refusals as `open_table`.
    fn restart_table(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
    ) -> impl Future<Output = PortResult<TableSnapshot>> + Send;

    /// Whether this placement counts a person as having seen a step only when the page says so
    /// (`acknowledge`): a preview's cohort barrier. Only then is the acknowledgement route
    /// mounted; a placement that does not (the hosted one) has no such route, and the page is
    /// told not to send one (`TableSnapshot::reports_seen`).
    fn observes_display(&self) -> bool {
        false
    }

    /// The page says it has drawn the step of the table with this `revision` (`step` is its
    /// state). Only this, never a read, lets a preview count a person as having seen a step, and
    /// only the step and revision last delivered to that person. A stranger or a missing session
    /// is `NotFound`. Only called when `observes_display`; the default refuses.
    fn acknowledge(
        &self,
        _who: &Actor,
        _session: SessionId,
        _revision: u64,
        _step: PlacementKind,
    ) -> impl Future<Output = PortResult<()>> + Send {
        async { Err(PortError::NotFound) }
    }
}

/// A host's answer to a room-code request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestDecision {
    Approve(InvitationKind),
    Deny,
}

/// Campaigns, invitations, the lobby and display pairing (S1). Every id from the caller is
/// checked against the caller's membership; a foreign id is `NotFound`.
pub trait CampaignDirectory: Send + Sync + 'static {
    /// Creates one campaign per operation from the adventure catalog: the adventure the host chose
    /// (`adventure`, a catalog id; an id the catalog does not list is `Forbidden`) or the catalog's
    /// default, rated Mature when the adventure allows it (the host's saved rating plays no part).
    fn play_now_campaign(
        &self,
        who: &Actor,
        operation: OperationId,
        adventure: Option<&str>,
    ) -> impl Future<Output = PortResult<CampaignId>> + Send;

    /// Binds a replacement durably: this operation closes `old_session` for `adventure_id` and
    /// made `campaign`. A repeat of the same request returns the first binding; a different
    /// request under the same operation is `Forbidden`. Touches no table.
    fn bind_replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<ReplacementBinding>> + Send;

    /// The binding this operation made for exactly this request; a different request under the
    /// same operation is `Forbidden`.
    fn replacement(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
    ) -> impl Future<Output = PortResult<Option<ReplacementBinding>>> + Send;

    /// Records the lobby a bound replacement opened, so its replay never opens a second one.
    fn replacement_opened(
        &self,
        who: &Actor,
        operation: OperationId,
        old_session: SessionId,
        adventure_id: &str,
        session: SessionId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// Whether the adventure catalog lists `adventure_id`, answered without loading the dashboard.
    fn lists_adventure(&self, adventure_id: &str) -> impl Future<Output = PortResult<bool>> + Send;

    /// The host's live table (a started table before an open lobby), found by one exact lookup
    /// that does not depend on the dashboard's bounded campaign list; `None` when the host has
    /// none. An unreadable answer is an error, never `None`.
    fn hosted_table(
        &self,
        who: &Actor,
    ) -> impl Future<Output = PortResult<Option<HostedTable>>> + Send;

    /// Withdraws a campaign that Play now just created and could not give a lobby (another table
    /// opened first), so it never shows on the host's dashboard. Only the host of a campaign that
    /// has never had a session may discard it; a lobby that opens at the same moment keeps the
    /// campaign (`Forbidden` for the discard), decided atomically by the owner.
    fn discard_new_campaign(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    fn campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<CampaignSettingsView>> + Send;

    fn save_campaign_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
        draft: CampaignDraft,
    ) -> impl Future<Output = PortResult<CampaignSettingsView>> + Send;

    /// The game launcher's own settings for a campaign (#2021), for any member; only the host may
    /// change them (`can_edit`). An implementation that does not keep them yet answers
    /// `Unavailable`, never a made-up value.
    fn launcher_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<LauncherSettingsView>> + Send;

    /// Replaces the launcher settings, already checked by `validate_launcher_settings`. The host
    /// only; once the campaign's game has started, only sound and pictures may change
    /// (`LauncherSettings::with_live_from`), anything else is `Forbidden`.
    fn save_launcher_settings(
        &self,
        who: &Actor,
        campaign: CampaignId,
        settings: LauncherSettings,
    ) -> impl Future<Output = PortResult<LauncherSettingsView>> + Send;

    fn dashboard(&self, who: &Actor) -> impl Future<Output = PortResult<DashboardView>> + Send;

    /// Play history of one account, newest first, paged by an opaque cursor (S1 owns the data).
    fn play_sessions(
        &self,
        account: AccountId,
        cursor: Option<&str>,
    ) -> impl Future<Output = PortResult<PlaySessionsView>> + Send;

    /// The campaigns the account may see spending controls for, for display. This list may be
    /// bounded: it is never what decides whether a write is allowed (see the two methods below).
    fn funding_targets(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<Vec<FundingTarget>>> + Send;

    /// The target of one open table the account is an active member of, found directly and never
    /// through a bounded list; `None` when the account has no part in that table or it is not open.
    /// The default searches `funding_targets`.
    fn funding_target_of_session(
        &self,
        account: AccountId,
        session: SessionId,
    ) -> impl Future<Output = PortResult<Option<FundingTarget>>> + Send {
        async move {
            Ok(self
                .funding_targets(account)
                .await?
                .into_iter()
                .find(|target| target.live_session == Some(session)))
        }
    }

    /// The target of one campaign the account is an active member of, found directly and never
    /// through a bounded list; `None` when it has no part in it. The default searches
    /// `funding_targets`.
    fn funding_target_of_campaign(
        &self,
        account: AccountId,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<Option<FundingTarget>>> + Send {
        async move {
            Ok(self
                .funding_targets(account)
                .await?
                .into_iter()
                .find(|target| target.campaign == campaign))
        }
    }

    /// Names of the active campaigns the account hosts or owns (closing is blocked by them).
    fn closure_blockers(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<Vec<String>>> + Send;

    fn campaign(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<CampaignOverview>> + Send;

    /// The link is shown once; the directory keeps only a digest of it.
    fn create_invitation(
        &self,
        who: &Actor,
        campaign: CampaignId,
        kind: InvitationKind,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<InvitationCreated>> + Send;

    fn revoke_invitation(
        &self,
        who: &Actor,
        campaign: CampaignId,
        invitation_id: &str,
    ) -> impl Future<Output = PortResult<CampaignOverview>> + Send;

    fn rotate_code(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<CampaignOverview>> + Send;

    fn decide_join_request(
        &self,
        who: &Actor,
        campaign: CampaignId,
        request_id: &str,
        decision: RequestDecision,
    ) -> impl Future<Output = PortResult<CampaignOverview>> + Send;

    fn leave(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    fn open_lobby(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<SessionId>> + Send;

    /// Play now's open of the campaign its operation made: as [`Self::open_lobby`], but a campaign
    /// that already had a session that ended is never opened again (`Refused(TableWithdrawn)`,
    /// nothing opened), decided atomically by the owner, so no retry or replay of a Play now
    /// operation reopens a table the host ended.
    fn open_play_now_lobby(
        &self,
        who: &Actor,
        campaign: CampaignId,
    ) -> impl Future<Output = PortResult<SessionId>> + Send;

    fn lobby(
        &self,
        who: &Actor,
        session: SessionId,
    ) -> impl Future<Output = PortResult<LobbyView>> + Send;

    /// The preview of a usable invitation; every failure omits it and carries only a reason.
    fn join_preview(&self, token: &str) -> impl Future<Output = PortResult<InvitePreview>> + Send;

    fn join_accept(
        &self,
        who: &Actor,
        token: &str,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<CampaignId>> + Send;

    fn code_lookup(
        &self,
        who: &Actor,
        code: &str,
    ) -> impl Future<Output = PortResult<InvitePreview>> + Send;

    fn code_request(
        &self,
        who: &Actor,
        code: &str,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<JoinRequested>> + Send;
}

/// What an account may do in the operator console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorGrant {
    pub capabilities: Vec<OperatorCapability>,
    /// Whether the operator passed the second factor for this sign-in.
    pub has_second_factor: bool,
}

/// One console action to record (`planning/admin-controls.md` section 3): who, on their live
/// second step, did what to which target, why, under which operation id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub caller: df_customer::staff::StaffCaller,
    pub operator_label: String,
    pub action: AuditAction,
    pub target: df_customer::operator_contract::OperatorAuditTarget,
    pub reason: String,
    pub operation: OperationId,
}

/// Where a staff action stands once admitted.
#[derive(Debug)]
pub enum ActionAdmission {
    /// This operation finished before: its audit row's id. Nothing runs again.
    Replayed { audit_id: String },
    /// Apply the effect, then `finish_action`.
    Ready(Box<df_customer::staff_actions::ActionTicket>),
}

/// Whether an audit entry was newly recorded or replayed an identical earlier request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditAppendOutcome {
    Recorded(String),
    Replayed(String),
}

/// Operator grants, staff two-step (`planning/staff-access.md`) and the audit log.
pub trait OperatorDirectory: Send + Sync + 'static {
    /// What this sign-in session may do: the capabilities of the account's grant, with
    /// `has_second_factor` true only once this session passed its second step.
    fn grant(
        &self,
        caller: df_customer::staff::StaffCaller,
    ) -> impl Future<Output = PortResult<Option<OperatorGrant>>> + Send;

    /// The set-up page: the pending authenticator secret of the caller's emailed link.
    fn reveal_enrolment(
        &self,
        caller: df_customer::staff::StaffCaller,
        token: &str,
        label: &str,
    ) -> impl Future<Output = PortResult<df_account_app::wire::StaffEnrolmentView>> + Send;

    /// The first code activates the caller's authenticator.
    fn confirm_enrolment(
        &self,
        caller: df_customer::staff::StaffCaller,
        token: &str,
        code: &str,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// This sign-in session's second step.
    fn prove_session(
        &self,
        caller: df_customer::staff::StaffCaller,
        code: &str,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// The Staff page rows (masked emails).
    fn staff(&self) -> impl Future<Output = PortResult<df_account_app::wire::StaffView>> + Send;

    /// Appends the entry; a repeated operation id returns the first entry's id.
    fn append_audit(&self, entry: AuditEntry) -> impl Future<Output = PortResult<String>> + Send;

    /// Appends the entry and reports whether it was newly recorded or an identical replay.
    fn append_audit_outcome(
        &self,
        entry: AuditEntry,
    ) -> impl Future<Output = PortResult<AuditAppendOutcome>> + Send {
        async move {
            self.append_audit(entry)
                .await
                .map(AuditAppendOutcome::Recorded)
        }
    }

    /// The newest audit rows, newest first.
    fn audit(&self) -> impl Future<Output = PortResult<Vec<AuditRow>>> + Send;

    /// Admits a staff action: replay, refusals, then the fresh code
    /// (`planning/admin-controls.md` section 3). `code` is `None` only for re-send links.
    fn begin_action(
        &self,
        caller: df_customer::staff::StaffCaller,
        request: df_customer::staff_actions::StaffActionRequest,
        code: Option<&str>,
    ) -> impl Future<Output = PortResult<ActionAdmission>> + Send;

    /// Consumes the action's proof and records its audit row and reason; returns the row's id.
    fn finish_action(
        &self,
        ticket: df_customer::staff_actions::ActionTicket,
        outcome: df_customer::operator_contract::OperatorAuditOutcome,
    ) -> impl Future<Output = PortResult<String>> + Send;

    /// The reason kept for an operation (a suspension's banner).
    fn reason(
        &self,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<Option<String>>> + Send;

    /// One audit row by id and the operation of a reverse of it that applied or may have
    /// (`planning/admin-controls.md` section 13).
    fn audit_entry(
        &self,
        id: df_customer::operator_contract::OperatorAuditId,
    ) -> impl Future<
        Output = PortResult<
            Option<(
                df_customer::operator_contract::OperatorAuditRecord,
                Option<OperationId>,
            )>,
        >,
    > + Send;
}

/// Generated media of an account (O2's media catalog owns the data; see `df-assets`
/// `AssetRecord`/`AssetKind`/`AssetState` in `catalog_record.rs` and `CatalogService`).
pub trait AssetsPort: Send + Sync + 'static {
    fn list(
        &self,
        account: AccountId,
        kind: Option<AssetKind>,
        campaign_id: Option<&str>,
        cursor: Option<&str>,
    ) -> impl Future<Output = PortResult<AssetsView>> + Send;

    /// Holds or releases one asset of the account; a foreign asset is `NotFound`.
    fn set_hold(
        &self,
        act: OperatorAct,
        account: AccountId,
        asset_id: &str,
        held: bool,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;
}

/// A request for a copy of an account's data, as the store recorded it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportJob {
    /// Where the copy stands: `Requested` until it is prepared, `Ready` when it can be downloaded.
    pub status: ExportStatus,
    /// When the job was recorded, in milliseconds since the epoch.
    pub requested_at_ms: Option<u64>,
}

/// The most pages of statement lines, and of generated media, one copy reads. A copy that needs
/// more is refused, never cut; whoever prepares a copy reads the same pages the download does.
pub const EXPORT_PAGE_LIMIT: usize = 200;

/// One reserved download slot, named by the row the reservation created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReservation {
    /// An id unique to the reservation within its account.
    pub id: String,
}

/// The most times one operation id may be served again after its copy was delivered: a response
/// that was lost on the way can be fetched again under the same operation id without spending
/// another slot, but a file cannot be fetched for free without limit. Only a copy actually
/// delivered again counts (`confirm_export_download` counts it); a repeat whose copy could not be
/// prepared counts nothing, so failed attempts never use up the recovery.
pub const MAXIMUM_DOWNLOAD_REPLAYS: u32 = 2;

/// How long a reservation may stay unconfirmed, in milliseconds. A request that was cancelled or
/// whose give-back failed leaves its reservation unconfirmed; past this deadline the port treats
/// it as abandoned and gives its slot back itself, the next time it admits a download for the
/// account. So a failed or refused cleanup never strands quota. An abandoned reservation can no
/// longer be confirmed: a copy that took longer than this is never delivered without its slot.
pub const EXPORT_BUILD_DEADLINE_MS: u64 = 120_000;

/// The answer to asking, atomically, for one download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadAdmission {
    /// A data action was spent for this operation id and the reservation names it. The caller
    /// confirms it with `confirm_export_download` once the copy is ready, or gives it back with
    /// `release_export_download` if the copy cannot be prepared.
    Reserved(ExportReservation),
    /// A copy was already delivered under this operation id (`confirm_export_download` ran) and
    /// fewer than `MAXIMUM_DOWNLOAD_REPLAYS` repeats of it were delivered: this is a repeat after a
    /// lost response. Nothing was spent or counted; the caller confirms the reservation again only
    /// when its copy is ready (which counts the repeat), and nothing is ever released for it.
    Replayed(ExportReservation),
    /// Another request for this operation id is still preparing its copy (its reservation is
    /// unconfirmed and not past `EXPORT_BUILD_DEADLINE_MS`). Nothing was spent; the caller builds
    /// nothing and answers "in progress, try again".
    InProgress,
    /// The quota is used up, or the delivered operation id has been served
    /// `MAXIMUM_DOWNLOAD_REPLAYS` times already: nothing was spent.
    QuotaExhausted,
}

/// The answer to asking, atomically, for a copy of an account's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportAdmission {
    /// The job did not exist and the quota had room: both were recorded together.
    Created(ExportJob),
    /// The account already has a job (a second tab, a repeat after a lost answer): nothing was
    /// spent and nothing was recorded.
    Existing(ExportJob),
    /// The quota is used up: nothing was recorded and nothing was spent.
    QuotaExhausted,
}

/// Email preferences and data-export status (B's account service owns the real store).
///
/// Every export method without an adapter refuses with `PortError::Unavailable` ("this adapter does
/// not support it: nothing happened"): a default never pretends to have recorded, withdrawn or read
/// anything, and a copy that cannot be completed is refused, never delivered as if whole.
pub trait AccountExtrasPort: Send + Sync + 'static {
    fn preferences(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<EmailPreferences>> + Send;

    fn save_preferences(
        &self,
        account: AccountId,
        preferences: EmailPreferences,
        operation: OperationId,
    ) -> impl Future<Output = PortResult<()>> + Send;

    /// Where the account's copy stands; a requested job becomes ready when the copy is prepared.
    fn export_status(
        &self,
        account: AccountId,
    ) -> impl Future<Output = PortResult<(ExportStatus, Option<u64>)>> + Send;

    /// How many data actions (requests and downloads) the account has left in the quota's window.
    /// A reservation left unconfirmed past `EXPORT_BUILD_DEADLINE_MS` does not count: it is
    /// abandoned, and the next admission gives it back.
    /// A read for refusing early, before a password is checked or a record is read; it spends
    /// nothing and is not the authority (`admit_export_request` and `admit_export_download` are).
    fn export_allowance(
        &self,
        _account: AccountId,
        _quota: DataQuota,
    ) -> impl Future<Output = PortResult<u32>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// Asks for a copy in ONE atomic step (one transaction or one lock): if the account already has
    /// a job the answer is that job and nothing changes; otherwise, if the quota has room, the
    /// allowance is reserved and the job is inserted together; otherwise nothing at all. No job is
    /// ever visible before the quota decision, and there is nothing to cancel afterwards. A failed
    /// or interrupted call leaves neither a job nor a spend.
    fn admit_export_request(
        &self,
        _account: AccountId,
        _operation: OperationId,
        _quota: DataQuota,
    ) -> impl Future<Output = PortResult<ExportAdmission>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// Whether this operation id already holds a download reservation that a repeat does not
    /// spend for: a delivered copy (`confirm_export_download` ran for it), or one still being
    /// prepared (unconfirmed and not past `EXPORT_BUILD_DEADLINE_MS`). A read: the handler asks it
    /// when the allowance is used up, because a repeat of a held download spends nothing and must
    /// reach admission at zero allowance (to be served again, or told it is still in progress).
    fn export_download_held(
        &self,
        _account: AccountId,
        _operation: OperationId,
    ) -> impl Future<Output = PortResult<bool>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// Reserves one data action for a download, atomically, keyed by the download's operation id.
    /// First it gives back, in the same step, every reservation of the account that is still
    /// unconfirmed past `EXPORT_BUILD_DEADLINE_MS` (abandoned by a cancelled request or a failed
    /// cleanup). Then, for this operation id: a delivered one answers `Replayed` with its
    /// reservation and spends and counts nothing (once `MAXIMUM_DOWNLOAD_REPLAYS` repeats were
    /// delivered, `QuotaExhausted`); one still being prepared answers `InProgress`; a new one with
    /// room in the quota spends one slot and answers `Reserved`; otherwise `QuotaExhausted`. The
    /// reservation names exactly the row that spent the slot.
    fn admit_export_download(
        &self,
        _account: AccountId,
        _operation: OperationId,
        _quota: DataQuota,
    ) -> impl Future<Output = PortResult<DownloadAdmission>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// Records, atomically, that the reservation's copy is being delivered; the caller delivers
    /// the copy only when this succeeds.
    ///
    /// - An unconfirmed reservation within `EXPORT_BUILD_DEADLINE_MS` becomes delivered: its slot
    ///   is spent for good, its operation id can be served again without spending, and
    ///   `release_export_download` no longer returns the slot.
    /// - A reservation that is gone (released, given back as abandoned, never made) or unconfirmed
    ///   past the deadline (abandoned, given back here if it is still there) answers
    ///   `PortError::NotFound`: its slot is not spent, so its copy must not be delivered.
    /// - A delivered reservation (a `Replayed` admission) counts one repeat while fewer than
    ///   `MAXIMUM_DOWNLOAD_REPLAYS` were delivered, and answers `PortError::Throttled` after, so
    ///   concurrent repeats cannot deliver more than the bound.
    fn confirm_export_download(
        &self,
        _account: AccountId,
        _reservation: &ExportReservation,
    ) -> impl Future<Output = PortResult<()>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// Gives back the data action that one reservation took, atomically, because the copy could not
    /// be prepared after the slot was taken: the customer never loses a slot without receiving a
    /// file. It deletes that reservation and no other (a late failure cannot return someone else's
    /// slot), only while it is unconfirmed (a delivered copy keeps its slot), and a reservation
    /// already released or never made changes nothing.
    fn release_export_download(
        &self,
        _account: AccountId,
        _reservation: &ExportReservation,
    ) -> impl Future<Output = PortResult<()>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// One page of the character templates the account owns, as their stored data (not labels
    /// made from ids), in a stable order, bounded by `request` (a record count and a byte
    /// budget: see `ExportPageRequest`; stop reading at the bound). An adapter that cannot supply
    /// real template data must refuse.
    fn character_templates(
        &self,
        _account: AccountId,
        _request: ExportPageRequest<'_>,
    ) -> impl Future<Output = PortResult<ExportPage<ExportCharacter>>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// One page of the campaigns the account belongs to, each with the entries of its record that
    /// the account's own audience may read: never other people's private notes, hidden
    /// game-master state or anything operator-only. Ordered by campaign, then entry; `limit`
    /// counts entries (a campaign with none counts one), and `request.max_bytes` bounds the
    /// estimated bytes of the entries read, so a campaign with many entries spans pages, appearing
    /// again on the next page with the following entries, and the caller joins them. An adapter
    /// that cannot filter by audience must refuse.
    fn campaign_excerpts(
        &self,
        _account: AccountId,
        _request: ExportPageRequest<'_>,
    ) -> impl Future<Output = PortResult<ExportPage<ExportCampaignExcerpt>>> + Send {
        async { Err(PortError::Unavailable) }
    }

    /// One page of the files the account uploaded, in a stable order, bounded by `request` (see
    /// `ExportPageRequest`). Generated media is not an upload (see `AssetsPort`).
    fn owned_uploads(
        &self,
        _account: AccountId,
        _request: ExportPageRequest<'_>,
    ) -> impl Future<Output = PortResult<ExportPage<ExportUpload>>> + Send {
        async { Err(PortError::Unavailable) }
    }
}

/// The uploaded-portrait review queue (O2).
pub trait ReviewQueue: Send + Sync + 'static {
    fn pending(&self) -> impl Future<Output = PortResult<Vec<ReviewItem>>> + Send;

    fn decide(
        &self,
        act: OperatorAct,
        item_id: &str,
        decision: ReviewDecision,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;
}

/// Operator reads and actions for live game tables (`planning/live-tables.md` sections 2.6 & 3).
pub trait OperatorTables: Send + Sync + 'static {
    fn list(
        &self,
        health: Option<TableHealth>,
        query: Option<&str>,
    ) -> impl Future<Output = PortResult<TableListView>> + Send;

    fn detail(
        &self,
        session: SessionId,
    ) -> impl Future<Output = PortResult<TableDetailView>> + Send;

    fn act(
        &self,
        act: OperatorAct,
        session: SessionId,
        action: TableAction,
    ) -> impl Future<Output = PortResult<ActionOutcome>> + Send;
}

/// The ports a deployment composes. One bundle keeps the state and handlers at three type
/// parameters; the fakes are one implementation and composition supplies the real one.
pub trait Ports: Send + Sync + 'static {
    type Finance: FinancePort;
    type Checkout: CheckoutPort;
    type Campaigns: CampaignDirectory;
    type Operators: OperatorDirectory;
    type Review: ReviewQueue;
    type Assets: AssetsPort;
    type Extras: AccountExtrasPort;
    type Placement: TablePlacement;
    type OperatorTables: OperatorTables;

    fn finance(&self) -> &Self::Finance;
    fn checkout(&self) -> &Self::Checkout;
    fn campaigns(&self) -> &Self::Campaigns;
    fn operators(&self) -> &Self::Operators;
    fn review(&self) -> &Self::Review;
    fn assets(&self) -> &Self::Assets;
    fn extras(&self) -> &Self::Extras;
    fn placement(&self) -> &Self::Placement;
    fn operator_tables(&self) -> &Self::OperatorTables;
}
