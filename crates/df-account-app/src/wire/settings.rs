use serde::{Deserialize, Serialize};

use super::default_closure_state;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInMethod {
    Password,
    Google,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosureState {
    Open,
    Closing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EmailPreferences {
    pub product_news: bool,
    pub session_reminders: bool,
    /// Transactional mail is always sent; shown so the form cannot imply otherwise.
    pub transactional_always_on: bool,
}

impl EmailPreferences {
    /// What a customer who never saved a choice has, and what a staff profile reset restores:
    /// product news off, session reminders on.
    pub const DEFAULT: Self = Self {
        product_news: false,
        session_reminders: true,
        transactional_always_on: true,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportStatus {
    NotRequested,
    Requested,
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsView {
    pub email: String,
    pub display_name: Option<String>,
    pub sessions: Vec<DeviceSession>,
    pub closure_blockers: Vec<ClosureBlocker>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub is_verified: bool,
    #[serde(default)]
    pub terms_version: Option<String>,
    #[serde(default)]
    pub terms_accepted_at_ms: Option<u64>,
    #[serde(default)]
    pub adult_attested_at_ms: Option<u64>,
    #[serde(default = "default_closure_state")]
    pub closure_state: ClosureState,
    #[serde(default)]
    pub sign_in_methods: Vec<SignInMethod>,
    #[serde(default)]
    pub email_preferences: EmailPreferences,
    #[serde(default = "default_export_status")]
    pub export_status: ExportStatus,
}

fn default_export_status() -> ExportStatus {
    ExportStatus::NotRequested
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSession {
    #[serde(default)]
    pub session_id: String,
    pub device: DeviceKind,
    pub signed_in_at_ms: u64,
    pub last_seen_at_ms: u64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Phone,
    Tablet,
    Desktop,
    Unknown,
}

/// What must be settled before the account can close (J14; S1 8.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ClosureBlocker {
    HostsActiveCampaign { campaign_name: String },
    PurchasedBalance { amount_micro_dollars: u64 },
    PendingHolds { amount_micro_dollars: u64 },
    OpenDispute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    pub display_name: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseAccountRequest {
    pub password: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeEmailRequest {
    pub new_email: String,
    pub password: String,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub password: String,
    pub confirmation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailPreferencesRequest {
    pub product_news: bool,
    pub session_reminders: bool,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub password: String,
    pub operation: String,
}

/// The prepared copy of the account's data, answered to `POST /app/api/settings/export/download`
/// after the password (or a fresh Google confirmation) is checked again. The browser saves
/// `document` as `filename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDocumentView {
    pub filename: String,
    pub document: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportView {
    pub status: ExportStatus,
    pub requested_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeSessionRequest {
    /// One sign-in session id, as listed in `SettingsView::sessions`.
    pub session_id: String,
}

/// Plain numbers for the dashboard, computed server-side from the account's own records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AccountStats {
    pub played_seconds_total: u64,
    pub played_seconds_this_month: u64,
    pub play_sessions: u64,
    pub campaigns_active: u64,
    pub campaigns_archived: u64,
    pub characters: u64,
    pub players_hosted: u64,
    pub assets_generated: u64,
    pub spent_this_month_micro_dollars: u64,
    pub spent_lifetime_micro_dollars: u64,
    /// The part of the lifetime spend that was spent at tables (time and what the table's
    /// requests cost), not on things made for the account itself such as a hero's portrait.
    #[serde(default)]
    pub spent_at_tables_micro_dollars: u64,
    /// Table spend divided by total table-hours; zero when nothing was played.
    pub average_spend_per_table_hour_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySessionRow {
    pub session_id: String,
    pub campaign_id: String,
    pub campaign_name: String,
    pub started_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub duration_seconds: u64,
    pub players: u32,
    pub spent_micro_dollars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySessionsView {
    pub sessions: Vec<PlaySessionRow>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Portrait,
    Scene,
    Music,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetHoldState {
    Ready,
    Held,
    Retained,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRow {
    pub asset_id: String,
    pub kind: AssetKind,
    pub campaign_id: Option<String>,
    pub campaign_name: Option<String>,
    pub created_at_ms: u64,
    pub size_bytes: u64,
    /// Thumbnail through the existing media URL scheme (`/app/assets/...` is the bundle;
    /// media bytes use this server-provided path).
    pub thumbnail_url: Option<String>,
    /// Where the whole asset opens (a picture to view, a track or clip to play), through the same
    /// server-provided media scheme; `None` when there is nothing to open yet.
    #[serde(default)]
    pub media_url: Option<String>,
    pub hold_state: AssetHoldState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetsView {
    pub assets: Vec<AssetRow>,
    pub next_cursor: Option<String>,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedView {
    pub delete_after_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedView {
    pub revoked: u64,
}
