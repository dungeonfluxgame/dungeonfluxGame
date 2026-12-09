//! JSON shapes shared with S1's campaign API (decision 29; S1 plan sections 7 and 8):
//! dashboard, campaign membership, invitations, joining, lobby and display pairing. S1 owns every
//! endpoint and rule behind them; these types are the proposed
//! contract, served by a fake until S1's `df-campaign-wire` crate lands (TODO(S1): replace this
//! module with that crate's types). Paths live under `/app/api/campaigns`, `/app/api/sessions`,
//! `/app/api/join` and `/app/api/display`.

use serde::{Deserialize, Serialize};

pub use df_campaign_wire::{QrModules, table::*};

use crate::wire::{PacePreset, PresetOffer};

/// Why a campaign request was refused. It rides beside the envelope's `code` (S1 plan 7) and every
/// invitation refusal omits the preview, so a revoked link tells its holder nothing about the
/// table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Expired,
    Revoked,
    Exhausted,
    /// Every seat is taken.
    Full,
    ContributorsFull,
    AlreadyJoined,
    /// Unknown, malformed or no longer valid: one answer for all.
    NoLongerValid,
    NotTakingRequests,
    RequestsFull,
    /// A removed person must be allowed back before a request can be approved.
    AllowBackFirst,
    DisplayLimit,
    StaleRevision,
    AccountClosing,
    EmailUnverified,
    /// Only the host (or a co-host allowed to start sessions) can change the table.
    NotManager,
    /// The host's credit does not cover opening the table.
    NotFunded,
    /// The table is not in a state this action applies to.
    NotOpenable,
    /// Another change to this table is in progress.
    IntentOpen,
    /// The same operation id was used for a different request.
    OperationReused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashboardView {
    pub campaigns: Vec<CampaignCard>,
    /// The catalog adventures Play now can start, the default first-listed by the catalog's order.
    #[serde(default)]
    pub adventures: Vec<AdventureOption>,
    /// Creating needs a verified email (S1 decision 12); joining does not.
    pub can_create: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignCard {
    pub campaign_id: String,
    pub name: String,
    pub role: CampaignRole,
    pub host_name: String,
    pub party_size: u8,
    pub last_played_at_ms: Option<u64>,
    pub last_saved_at_ms: Option<u64>,
    /// The campaign's open lobby or running session, if any.
    pub live_session_id: Option<String>,
    pub is_archived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignRole {
    Host,
    CoHost,
    Player,
    Contributor,
}

/// The four fields an invitation reveals before membership (plan 9.6, S1 8.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitePreview {
    pub campaign_name: String,
    pub host_name: String,
    pub scheduled_at_ms: Option<u64>,
    pub content_rating: ContentRating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentRating {
    Teen,
    Mature,
}

/// `GET join/pending`: the invitation remembered in the `__Host-df_join` cookie, if it is still
/// usable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInvitation {
    pub preview: Option<InvitePreview>,
}

/// The token travels in the body, never in a path (it came from the URL fragment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenBody {
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinAcceptRequest {
    /// The link's token, or `None` for the invitation remembered in the join cookie.
    pub token: Option<String>,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinAccepted {
    pub campaign_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomCodeLookupRequest {
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomCodeJoinRequest {
    pub code: String,
    pub operation: String,
}

/// A room code always ends in approval by the host (S1 8.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequested {
    pub campaign_name: String,
}

/// Defaults and preset offers used by server-owned campaign creation (S1 8.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WizardCatalog {
    pub adventures: Vec<AdventureOption>,
    pub maximum_seats: u8,
    pub presets: Vec<PresetOffer>,
    pub is_proposed_pricing: bool,
    pub custom_minimum_cents_per_hour: u32,
    pub custom_maximum_cents_per_hour: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdventureOption {
    pub adventure_id: String,
    pub name: String,
    pub summary: String,
    /// The card picture, a path the app bundle serves.
    pub picture_url: String,
    /// The fewest seats the adventure plays with.
    pub min_seats: u8,
    /// The most seats the adventure plays with.
    pub max_seats: u8,
    /// The adventure Play now starts when none is chosen.
    pub is_default: bool,
    pub ratings: Vec<ContentRating>,
    pub rules_text: String,
}

/// Campaign defaults and business settings persisted by the campaign service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignDraft {
    pub name: String,
    pub adventure_id: Option<String>,
    pub content_rating: Option<ContentRating>,
    pub seat_count: u8,
    pub hero_choice: HeroChoice,
    pub has_voice: bool,
    pub pictures: PictureDefault,
    pub pace: PacePreset,
    pub custom_ceiling_cents_per_hour: Option<u32>,
    /// The three delegations new co-hosts start with (S1 4.1).
    pub co_hosts_can_invite: bool,
    pub co_hosts_can_start: bool,
    pub co_hosts_can_export: bool,
    pub join_mode: JoinMode,
    pub funding: FundingModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeroChoice {
    /// Choose the hero in the lobby; picking a saved template is O2's (TODO(O2)).
    InLobby,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureDefault {
    Automatic,
    ExistingArtOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinMode {
    LinkOnly,
    LinkAndRoomCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundingModel {
    Sponsor,
    SharedPot,
}

/// `PUT campaigns/drafts/:draft/steps/:n` carries the whole draft; the step is in the path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveDraftRequest {
    pub draft: CampaignDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationRequest {
    pub operation: String,
}

/// The price and spending limit a customer was shown beside Play now. Credit consent is recorded
/// only for exactly this quote; the server refuses a different one with `PriceChanged`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenQuote {
    /// The table (session) the quote was shown for; a quote is valid for that table only.
    pub session_id: String,
    /// The price version of the quote shown.
    pub price_version: [u8; 16],
    /// The hourly rate shown, in micro-dollars; the server refuses the quote with `PriceChanged`
    /// when the table's rate is no longer this one.
    pub hourly_micro_dollars: u64,
    /// The spending limit shown, in micro-dollars.
    pub cap_micro_dollars: u64,
    /// The terms version shown.
    pub terms_version: i32,
}

/// `POST campaigns/play-now`: the operation, the catalog adventure to start (the default when none
/// is chosen) and the quote the customer saw. Without a quote the table opens and its lobby shows
/// the price for approval; nothing is consented.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayNowRequest {
    /// The idempotency key of this click; a repeat returns the same campaign.
    pub operation: String,
    /// The catalog adventure to start; the catalog default when absent.
    #[serde(default)]
    pub adventure_id: Option<String>,
    /// The price the host was shown for the table; credit is consented only for exactly this quote.
    #[serde(default)]
    pub quote: Option<SeenQuote>,
    /// The id of the open, unstarted lobby the host was offered to close in favour of
    /// `adventure_id`. Without it a different adventure than the open table's is refused with
    /// `TableAlreadyOpen`; if the open lobby is no longer this one it is refused too, and a table
    /// that has started is never closed (`TableRunning`).
    #[serde(default)]
    pub replace_session_id: Option<String>,
}

/// A campaign's stored media as the media service reports it. `Unavailable` means the read failed
/// or was late; it is never shown as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum StorageView {
    Known {
        /// Bytes of finished media kept for the campaign.
        committed_bytes: u64,
        /// Bytes set aside for media still being made or uploaded.
        reserved_bytes: u64,
    },
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignOverview {
    pub campaign_id: String,
    pub name: String,
    pub my_role: CampaignRole,
    pub can_invite: bool,
    pub can_open_lobby: bool,
    pub members: Vec<MemberRow>,
    pub invitations: Vec<InvitationRow>,
    pub join_requests: Vec<JoinRequestRow>,
    pub room_code: RoomCodeState,
    pub live_session_id: Option<String>,
    pub last_saved_at_ms: Option<u64>,
    /// The campaign's stored media totals from the media service.
    #[serde(default)]
    pub storage: StorageView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum RoomCodeState {
    /// The campaign does not take join requests by code.
    Off,
    Active {
        code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRow {
    pub display_name: String,
    pub role: CampaignRole,
    pub is_me: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationRow {
    pub invitation_id: String,
    pub kind: InvitationKind,
    pub uses: u32,
    pub maximum_uses: u32,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvitationKind {
    Player,
    /// Joins without a seat, sees pot totals and funds the table (S1 8.2).
    Contributor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequestRow {
    pub request_id: String,
    pub display_name: String,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateInvitationRequest {
    pub kind: InvitationKind,
    pub operation: String,
}

/// The link is shown once; the server keeps only its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationCreated {
    pub invitation_id: String,
    pub link: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveRequestBody {
    pub role: InvitationKind,
    pub operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyOpened {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyView {
    pub session_id: String,
    pub campaign_id: String,
    pub campaign_name: String,
    /// Host, or co-host with the start delegation: may start, pair and unpair displays.
    pub can_manage: bool,
    pub start_blockers: Vec<StartBlocker>,
    pub members: Vec<LobbyMember>,
    pub funding_note: FundingNote,
    pub has_started: bool,
    /// How often the screen reads the lobby again (S1 `lobby_poll_seconds`).
    pub poll_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LobbyMember {
    pub display_name: String,
    pub is_me: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundingNote {
    NoChargeUntilHostStarts,
    WaitingForSponsor,
    HostCredit(HostCreditView),
}

/// Finance's customer-safe host quote; amounts are exact USD micro-dollars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCreditView {
    pub price_version: [u8; 16],
    pub hourly_micro_dollars: u64,
    pub available_micro_dollars: u64,
    pub cap_micro_dollars: u64,
    pub terms_version: i32,
    pub consented_at_ms: Option<i64>,
    pub is_fundable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostConsentRequest {
    pub price_version: [u8; 16],
    /// The hourly rate the host was shown; consent is refused as stale when the rate differs.
    pub hourly_micro_dollars: u64,
    pub cap_micro_dollars: u64,
    pub terms_version: i32,
    pub operation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartBlocker {
    NoSeatedMembers,
    FundingNotReady,
    SessionNotInLobby,
    CampaignArchived,
}

/// The session page's view of one table: what the table is doing, what the story's start is
/// doing, the one action this person may be offered and, once the table is ready, the links.
///
/// The server builds it (`df_portal::app_api` `launch_view`) and decides every field; the page
/// draws it. `display_url` (a television credential) is present only for a person who can manage
/// the table, and no link or QR is present unless the table is `Ready` or `Unresponsive`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameLaunchView {
    pub session_id: String,
    /// The session's campaign (hex): the game launcher loads and saves its settings by it.
    pub campaign_id: String,
    pub campaign_name: String,
    pub has_started: bool,
    pub can_manage: bool,
    pub poll_seconds: u32,
    /// The table's compare-and-set revision: an action carries the one it was offered under.
    pub revision: u64,
    pub table: PlacementView,
    pub start: StartView,
    /// The one action this person may take now (`df_campaign_wire::table::offer`).
    pub offered_action: Option<PlacementAction>,
    pub change_in_progress: bool,
    /// Opening needs funding the host has not set up: show "Set up funding" (a link to the lobby).
    pub funding_needed: bool,
    /// The table is a preview's scripted one: its start is a simulation, said so on the page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_simulated: bool,
    /// The table's placement counts a person as having seen a step only when the page reports it
    /// (`POST sessions/:id/seen`, a preview's cohort barrier); the page reports only then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reports_seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_qr: Option<QrModules>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_code: Option<String>,
}

impl std::fmt::Debug for GameLaunchView {
    /// Never prints a link, a code or a QR: they carry credentials.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted = |present: bool| if present { "<redacted>" } else { "None" };
        formatter
            .debug_struct("GameLaunchView")
            .field("table", &self.table)
            .field("start", &self.start)
            .field("offered_action", &self.offered_action)
            .field("display_url", &redacted(self.display_url.is_some()))
            .field("join_url", &redacted(self.join_url.is_some()))
            .field("join_qr", &redacted(self.join_qr.is_some()))
            .field("room_code", &redacted(self.room_code.is_some()))
            .finish_non_exhaustive()
    }
}

/// The body of `POST .../open-table` and `.../restart`: the operation id the browser holds and
/// the revision the page showed when the action was offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableActionRequest {
    /// The operation id (from `GET /app/api/operation`) the action is sent and replayed with.
    pub operation: String,
    /// The table revision the action was offered under; another revision is `stale_revision`.
    pub revision: u64,
}

/// The body of `POST sessions/:id/seen`: the page has drawn this step of the table (its state and
/// revision). The one thing that lets a preview count a person as having seen a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableSeenRequest {
    /// The revision of the table the page drew.
    pub revision: u64,
    /// The state of the table the page drew.
    pub step: PlacementKind,
}

/// Defaults are chosen by the campaign owner; funding may still need the host's consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayNowView {
    pub campaign_id: String,
    pub lobby: LobbyView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignSettingsView {
    pub draft: CampaignDraft,
    pub catalog: WizardCatalog,
    pub can_edit: bool,
}

/// The most lines, and the most veils, a table keeps.
pub const MAXIMUM_SAFETY_ENTRIES: usize = 20;
/// The longest line or veil, in characters.
pub const MAXIMUM_SAFETY_ENTRY_CHARS: usize = 120;
/// The most humour a story takes (`planning/gameplay-engine-redesign.md` K.22: 0 to 3).
pub const MAXIMUM_HUMOUR: u8 = 3;

/// The game launcher's settings for a campaign that `CampaignDraft` does not already hold: how the
/// story is told, pictures and video, session zero and the table's lines and veils. Content rating,
/// narration voices, scene pictures, pace, spending limit and who funds stay in `CampaignDraft`
/// (`GET/PUT campaigns/:id/settings`); these are `GET/PUT campaigns/:id/launcher-settings`.
///
/// Every field is required: a request that leaves one out is refused, never filled in. The server
/// validates them (`df_portal` `validate_launcher_settings`); the page only edits them.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherSettings {
    /// An AI narrator tells the story in its own words; without it, the written lines.
    pub storyteller: bool,
    /// The storyteller remembers earlier scenes and characters.
    pub story_memory: bool,
    /// Music made for each place, on the table display.
    pub music: bool,
    /// Players can hold to speak on their phones instead of typing.
    pub talk_to_characters: bool,
    /// The numbered choice chips on the table display.
    pub choice_hints: bool,
    /// How sharp the scene pictures are.
    pub picture_quality: PictureQuality,
    /// Short clips for story moments and the last hit of a fight.
    pub scene_video: bool,
    /// Session zero: the story's tone.
    pub tone: StoryTone,
    /// Session zero: how much humour, 0 (none) to `MAXIMUM_HUMOUR`.
    pub humour: u8,
    /// Session zero: how violence is described.
    pub violence: ViolenceDescription,
    /// Session zero: fewer choices and a guided prompt on a new player's first turns.
    pub novice_help: bool,
    /// Content the table will not play.
    pub lines: Vec<String>,
    /// Content the table plays off-screen.
    pub veils: Vec<String>,
}

impl LauncherSettings {
    /// These settings with the ones that may change once the game has started (sound and
    /// pictures: `music`, `picture_quality`; owner, 2026-11-30) taken from `requested`. A save
    /// after the start is accepted only when it equals this, so nothing else changes mid-game.
    #[must_use]
    pub fn with_live_from(&self, requested: &Self) -> Self {
        Self {
            music: requested.music,
            picture_quality: requested.picture_quality,
            ..self.clone()
        }
    }
}

impl std::fmt::Debug for LauncherSettings {
    /// Lines and veils can be personal, so only their counts are printed.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LauncherSettings")
            .field("storyteller", &self.storyteller)
            .field("story_memory", &self.story_memory)
            .field("music", &self.music)
            .field("talk_to_characters", &self.talk_to_characters)
            .field("choice_hints", &self.choice_hints)
            .field("picture_quality", &self.picture_quality)
            .field("scene_video", &self.scene_video)
            .field("tone", &self.tone)
            .field("humour", &self.humour)
            .field("violence", &self.violence)
            .field("novice_help", &self.novice_help)
            .field("lines", &format_args!("{} entries", self.lines.len()))
            .field("veils", &format_args!("{} entries", self.veils.len()))
            .finish()
    }
}

/// How sharp the pictures made for the story are: sharper ones take longer and cost more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureQuality {
    Low,
    Medium,
    High,
}

/// Session zero: the story's tone (`planning/gameplay-engine-redesign.md` K.22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryTone {
    Heroic,
    Grim,
    Whimsical,
}

/// Session zero: how violence is described.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolenceDescription {
    /// Told around, not shown.
    Implied,
    /// Described plainly.
    Plain,
}

/// `GET/PUT campaigns/:id/launcher-settings`: the settings and whether this person may change them
/// (the host only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherSettingsView {
    pub settings: LauncherSettings,
    pub can_edit: bool,
}
