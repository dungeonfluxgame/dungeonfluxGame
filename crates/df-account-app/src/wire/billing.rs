use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewView {
    pub balance: BalanceView,
    pub trial: TrialView,
}

/// The five amounts of plan 9.7, in micro-dollars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalanceView {
    pub purchased_available_micro_dollars: u64,
    pub promotional_available_micro_dollars: u64,
    pub allocated_micro_dollars: u64,
    pub reserved_micro_dollars: u64,
    pub consumed_this_month_micro_dollars: u64,
}

/// The free-play credit granted when the email address is verified (decision 3 and D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TrialView {
    AwaitingVerification {
        amount_micro_dollars: u64,
    },
    Active {
        granted_micro_dollars: u64,
        remaining_micro_dollars: u64,
    },
    Spent {
        granted_micro_dollars: u64,
    },
    /// The address is verified and eligible; the credit is being added and appears shortly.
    Pending,
    /// The credit could not be added yet and no refusal applies; support can help if it stays
    /// missing.
    Delayed,
    /// An address this account has used already received a trial, on another account or on one
    /// that was deleted. One trial per verified address, even after deletion; changing address
    /// does not undo it.
    NotEligible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditOffers {
    /// B's processor port is in test mode: nobody is charged a real amount (plan 17, PAY).
    pub is_test_mode: bool,
    /// How the customer can pay, one entry per configured processor. The customer chooses; none
    /// means checkout is unavailable.
    #[serde(default)]
    pub methods: Vec<PaymentMethod>,
    pub preset_amounts_cents: Vec<u32>,
    pub custom_minimum_cents: u32,
    pub custom_maximum_cents: u32,
}

/// One way to pay: the processor's name as the server knows it, and what the customer reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentMethod {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCheckoutRequest {
    pub amount_cents: u32,
    pub operation: String,
    /// The method the customer chose (`PaymentMethod::id`). Required when more than one is
    /// offered; a replay of an issued checkout ignores it.
    #[serde(default)]
    pub method: Option<String>,
}

/// Where the browser goes to pay. The return URL never credits anything (PAY-01).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutCreated {
    pub checkout_id: String,
    pub redirect_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutStatus {
    /// Paid or not, the processor has not told us yet.
    Pending,
    Paid,
    /// The card company opened a dispute: the credit is held, not lost, until it closes.
    OnHold,
    Failed,
    Cancelled,
    /// The payment page timed out (or was never issued and its window passed): nothing was
    /// charged.
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckoutView {
    pub checkout_id: String,
    pub amount_cents: u32,
    pub status: CheckoutStatus,
    /// How much of the credit a refund or a lost dispute has already taken back. Zero for a
    /// payment nothing was taken from.
    #[serde(default)]
    pub taken_back_cents: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacePreset {
    Story,
    Immersive,
    Cinematic,
    Custom,
}

/// A preset's table ceiling per active table-hour; `None` for Custom (the host sets it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetOffer {
    pub preset: PacePreset,
    pub ceiling_cents_per_hour: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FundingView {
    pub presets: Vec<PresetOffer>,
    /// True until the owner approves pricing: prices are shown as "proposed pilot pricing".
    pub is_proposed_pricing: bool,
    pub custom_minimum_cents_per_hour: u32,
    pub custom_maximum_cents_per_hour: u32,
    pub campaigns: Vec<CampaignFunding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignFunding {
    pub campaign_id: String,
    pub name: String,
    /// Only the host chooses the table's pace; others see it.
    pub can_choose_pace: bool,
    pub preset: PacePreset,
    pub ceiling_cents_per_hour: u32,
    /// The open lobby or running session whose pot this account can add to, if any.
    pub session: Option<SessionFunding>,
}

/// What the table has, in what the table pays (plan 9.9; F section 18.9, customer-safe by type).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFunding {
    pub session_id: String,
    pub pot_available_micro_dollars: u64,
    pub open_holds_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    /// What this account has put in and what of it the host may still use.
    pub own_allocation_micro_dollars: u64,
    pub own_remaining_micro_dollars: u64,
    /// How long the pot lasts at the pace ceiling, and at the recent rate when there is one.
    pub runway_at_ceiling_minutes: Option<u32>,
    pub runway_at_recent_rate_minutes: Option<u32>,
    pub funds: FundsState,
    /// Whether other players see each person's contribution (plan 9.9).
    pub contributions_visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundsState {
    Funded,
    Low,
    FundingRequired,
}

/// Adds credit from the caller's own balance to a session's pot, with the consent the plan asks
/// for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllocateRequest {
    pub session_id: String,
    pub amount_cents: u32,
    pub consents_to_host_spending: bool,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPaceRequest {
    pub campaign_id: String,
    pub preset: PacePreset,
    pub custom_ceiling_cents_per_hour: Option<u32>,
    pub operation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementFilter {
    #[default]
    All,
    TopUps,
    Spend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StatementTotals {
    pub topped_up_micro_dollars: u64,
    pub promotional_granted_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    pub refunded_micro_dollars: u64,
}

/// A stretch of instants, both ends included, in milliseconds since the epoch. The statements
/// filter asks for the union of a list of these: the exact UTC instants of the local days the
/// person chose, which can be more than one stretch when a clock change repeats a midnight. Open
/// ends are 0 and `u64::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstantRange {
    /// The first instant included.
    pub from_ms: u64,
    /// The last instant included.
    pub to_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthlySummary {
    /// `YYYY-MM` in UTC.
    pub month: String,
    pub topped_up_micro_dollars: u64,
    pub promotional_granted_micro_dollars: u64,
    pub spent_micro_dollars: u64,
    pub refunded_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignSpend {
    pub campaign_name: String,
    pub spent_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementsView {
    pub lines: Vec<StatementLine>,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub totals: StatementTotals,
    #[serde(default)]
    pub monthly: Vec<MonthlySummary>,
    #[serde(default)]
    pub per_campaign: Vec<CampaignSpend>,
}

/// One customer-safe statement line (plan 7.2): what, when, where, how much, its status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementLine {
    pub line_id: String,
    pub at_ms: u64,
    pub category: StatementCategory,
    pub campaign_name: Option<String>,
    pub quantity: Quantity,
    pub direction: Direction,
    pub amount_micro_dollars: u64,
    pub status: LineStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementCategory {
    TableTime,
    Narration,
    SceneImage,
    Portrait,
    Music,
    Purchase,
    TrialCredit,
    GoodwillCredit,
    TechnicalCredit,
    Refund,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "unit")]
pub enum Quantity {
    None,
    Seconds { seconds: u64 },
    AudioTenthsOfMinute { tenths: u64 },
    Images { count: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Adds to the balance (purchase, credit, refund reversal).
    Credit,
    /// Spends from the balance.
    Charge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineStatus {
    Settled,
    /// A hold or a session still settling: may still go down, never up.
    Provisional,
    Pending,
    Refunded,
}
