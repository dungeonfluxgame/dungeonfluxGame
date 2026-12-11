//! Every call the app makes to its server, and how each reply is read.
//!
//! A call is a value, so flows are tested natively: `request` gives the method, path, body and the
//! guard that proves the request came from our own page; `decode` turns a status and body into a
//! typed `Reply`. A mutation whose answer never arrives is `UnknownOutcome` (look before
//! repeating), a read that fails is `Unavailable` (plan 11).

pub mod integration;

use serde::{Serialize, de::DeserializeOwned};

use crate::wire::{
    API_PREFIX, Accepted, AccountStats, AdminAccountDetail, AdminAccountRow, AdminActionView,
    AdminSummary, AllocateRequest, ApiError, AssetsView, AuditRow, ChangeEmailRequest,
    ChangePasswordRequest, CheckoutCreated, CheckoutView, CloseAccountRequest, ClosedView,
    CreateCheckoutRequest, CreditOffers, DevVerifyLinkRequest, DevVerifyLinkView, DisputeRow,
    EmailPreferencesRequest, ErrorCode, ExportDocumentView, ExportRequest, ExportView,
    ForgotPasswordRequest, FundingView, GoodwillCreditRequest, LiveSessionRequest, LiveSessionView,
    OperationView, OverviewView, PlaySessionsView, ProfileRequest, ProviderRow, ReasonRequest,
    ReconciliationView, RefundRequest, ResetOutcome, ResetPasswordRequest, ReviewDecisionRequest,
    ReviewItem, RevokeSessionRequest, RevokedView, SessionView, SetPaceRequest, SettingsView,
    SignInRequest, SignUpRequest, StatementFilter, StatementsView, TableTokenRequest,
    TableTokenView, VerifyEmailRequest, VerifyOutcome,
};
use crate::wire_campaign::{
    ApproveRequestBody, CampaignOverview, CampaignSettingsView, CreateInvitationRequest,
    DashboardView, InvitationCreated, InvitePreview, JoinAcceptRequest, JoinAccepted,
    JoinRequested, LobbyOpened, LobbyView, OperationRequest, PendingInvitation, PlayNowRequest,
    RoomCodeJoinRequest, RoomCodeLookupRequest, SaveDraftRequest, TokenBody,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

impl Method {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

/// What proves a request came from our own page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Reads change nothing and carry no token.
    None,
    /// The session's (or pre-session) CSRF token in the `x-df-csrf` header.
    Csrf,
    /// The display device's calls (redeem, renew): the `SameSite=Strict` device cookie plus a
    /// custom `x-df-device` header; no token, because a TV that sat idle has none that is fresh
    /// (S1 8.5).
    Device,
}

/// One HTTP request, ready for `fetch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: Method,
    pub path: String,
    pub body: Option<String>,
    pub guard: Guard,
}

/// The provider-side operations an operator can act on by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSwitch {
    Pause,
    Resume,
}

/// A host's answer to a room-code request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinDecision {
    Approve(ApproveRequestBody),
    Deny(OperationRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiCall {
    Integration(integration::Call),
    Session,
    Operation,
    SignUp(SignUpRequest),
    SignIn(SignInRequest),
    SignOut,
    VerifyEmail(VerifyEmailRequest),
    DevVerifyLink(DevVerifyLinkRequest),
    ResendVerification,
    ForgotPassword(ForgotPasswordRequest),
    ResetPassword(ResetPasswordRequest),
    TableToken(TableTokenRequest),
    LiveSession(LiveSessionRequest),
    Overview,
    CreditOffers,
    CreateCheckout(CreateCheckoutRequest),
    Checkout {
        checkout_id: String,
    },
    Funding,
    SetPace(SetPaceRequest),
    Allocate(AllocateRequest),
    Statements {
        cursor: Option<String>,
        filter: StatementFilter,
        /// `None`: no dates chosen, every line. `Some(ranges)`: only lines at these instants (their
        /// union), and totals over exactly those; `Some` of an empty list is a period with no
        /// instants at all (a skipped day) and answers nothing, never all-time activity.
        ranges: Option<Vec<crate::wire::InstantRange>>,
    },
    AccountStats,
    PlaySessions {
        cursor: Option<String>,
    },
    Assets {
        kind: Option<crate::wire::AssetKind>,
        cursor: Option<String>,
    },
    Settings,
    SaveProfile(ProfileRequest),
    ChangeEmail(ChangeEmailRequest),
    ChangePassword(ChangePasswordRequest),
    SavePreferences(EmailPreferencesRequest),
    /// `POST settings/export`: asks for a copy of the account's data (password or fresh Google
    /// proof; a repeat while one is asked for or ready changes nothing).
    RequestExport(ExportRequest),
    /// `POST settings/export/download`: the prepared copy, only once its status is ready, with the
    /// password checked again. Each one is one of the account's three daily data actions.
    DownloadExport(ExportRequest),
    RevokeSession(RevokeSessionRequest),
    RevokeOtherSessions,
    RevokeAllSessions,
    CloseAccount(CloseAccountRequest),
    AdminSummary,
    AdminAccounts {
        query: String,
        standing: Option<String>,
        verified: Option<String>,
        has_balance: Option<String>,
        sort: Option<String>,
    },
    AdminAccount {
        account_id: String,
    },
    Refund(RefundRequest),
    GoodwillCredit(GoodwillCreditRequest),
    /// Staff actions on one account (`planning/admin-controls.md` section 5).
    AdminSuspend {
        account_id: String,
        request: crate::wire::AdminActionRequest,
    },
    AdminUnsuspend {
        account_id: String,
        request: crate::wire::AdminUnsuspendRequest,
    },
    AdminSignOutEverywhere {
        account_id: String,
        request: crate::wire::AdminActionRequest,
    },
    AdminResendLink {
        account_id: String,
        request: crate::wire::AdminResendRequest,
    },
    AdminRevokeSession {
        account_id: String,
        request: crate::wire::AdminRevokeSessionRequest,
    },
    AdminResetProfile {
        account_id: String,
        request: crate::wire::AdminProfileResetRequest,
    },
    AdminDelete {
        account_id: String,
        request: crate::wire::AdminHolderRequest,
    },
    AdminRestore {
        account_id: String,
        request: crate::wire::AdminHolderRequest,
    },
    AdminDeleteChild {
        account_id: String,
        request: crate::wire::AdminChildDeletionRequest,
    },
    AdminClearSignupFlag {
        account_id: String,
        request: crate::wire::AdminActionRequest,
    },
    /// `GET admin/suspension-records?email=`: what is kept about one address (dates only).
    SuspensionRecord {
        email: String,
    },
    /// `POST admin/suspension-records/erase`: erases an address's record after an objection.
    EraseSuspensionRecord(crate::wire::AdminRecordEraseRequest),
    Disputes,
    DisputeEvidence {
        dispute_id: String,
        request: ReasonRequest,
    },
    Reconciliation,
    Providers,
    SwitchProvider {
        provider_id: String,
        switch: ProviderSwitch,
        request: ReasonRequest,
    },
    ReviewQueue,
    DecideReview {
        item_id: String,
        request: ReviewDecisionRequest,
    },
    Audit,
    /// `POST admin/audit/{audit_id}/reverse`: undoes one applied audit row (section 13).
    ReverseAction {
        audit_id: String,
        request: crate::wire::AdminActionRequest,
    },
    Dashboard,
    /// `POST campaigns/play-now`: open (or resume) the host's table for a catalog adventure; credit
    /// is consented only for the quote the request carries.
    PlayNow(PlayNowRequest),
    CampaignSettings {
        campaign_id: String,
    },
    SaveCampaignSettings {
        campaign_id: String,
        request: SaveDraftRequest,
    },
    /// `POST staff/enrolment`: the pending authenticator secret of the set-up link.
    StaffReveal(crate::wire::StaffEnrolmentRequest),
    /// `POST staff/enrolment/confirm`: the first code.
    StaffConfirm(crate::wire::StaffConfirmRequest),
    /// `POST staff/second-step`: this sign-in's code.
    StaffSecondStep(crate::wire::StaffCodeRequest),
    /// `GET staff`: the staff list.
    StaffList,
    /// `GET admin/tables`: live game tables list and fleet header.
    AdminTables {
        health: Option<crate::wire::TableHealth>,
        query: Option<String>,
    },
    /// `GET admin/tables/:session_id`: one live game table's diagnostic detail.
    AdminTable {
        session_id: String,
    },
    /// `POST admin/tables/:session_id/{restart|stop|close}`: staff action on a live table.
    AdminTableAction {
        session_id: String,
        action: crate::wire::TableAction,
        request: crate::wire::TableActionRequest,
    },
    /// `GET campaigns/:id/launcher-settings`: the game launcher's own settings.
    LauncherSettings {
        campaign_id: String,
    },
    /// `PUT campaigns/:id/launcher-settings`: the whole launcher settings, the host only.
    SaveLauncherSettings {
        campaign_id: String,
        settings: crate::wire_campaign::LauncherSettings,
    },
    JoinPending,
    Campaign {
        campaign_id: String,
    },
    CreateInvitation {
        campaign_id: String,
        request: CreateInvitationRequest,
    },
    RevokeInvitation {
        campaign_id: String,
        invitation_id: String,
        request: OperationRequest,
    },
    RotateCode {
        campaign_id: String,
        request: OperationRequest,
    },
    DecideJoinRequest {
        campaign_id: String,
        request_id: String,
        decision: JoinDecision,
    },
    LeaveCampaign {
        campaign_id: String,
        request: OperationRequest,
    },
    OpenLobby {
        campaign_id: String,
        request: OperationRequest,
    },
    Lobby {
        session_id: String,
    },
    GameLaunch {
        session_id: String,
    },
    /// `POST sessions/:id/open-table`: open (or wake) the table.
    OpenTable {
        session_id: String,
        request: crate::wire_campaign::TableActionRequest,
    },
    /// `POST sessions/:id/seen`: the page has drawn this step of the table.
    TableSeen {
        session_id: String,
        request: crate::wire_campaign::TableSeenRequest,
    },
    /// `POST sessions/:id/restart`: restart the table.
    RestartTable {
        session_id: String,
        request: crate::wire_campaign::TableActionRequest,
    },
    CancelLobby {
        session_id: String,
        request: OperationRequest,
    },
    ConsentHostFunding {
        session_id: String,
        request: crate::wire_campaign::HostConsentRequest,
    },
    JoinPreview(TokenBody),
    JoinHold(TokenBody),
    JoinAccept(JoinAcceptRequest),
    CodeLookup(RoomCodeLookupRequest),
    CodeRequest(RoomCodeJoinRequest),
}

/// A decoded answer; `Err` is the server's typed refusal or a transport failure.
// One reply per request, moved once from the runtime into the model; boxing every variant
// would ripple through all reply handling for no runtime benefit.
#[allow(clippy::large_enum_variant, reason = "one reply per request")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Integration(integration::Answer),
    Session(Result<SessionView, ApiError>),
    Operation(Result<OperationView, ApiError>),
    SignedUp(Result<Accepted, ApiError>),
    SignedIn(Result<SessionView, ApiError>),
    SignedOut(Result<SessionView, ApiError>),
    Verified(Result<VerifyOutcome, ApiError>),
    DevVerifyLink(Result<DevVerifyLinkView, ApiError>),
    Resent(Result<Accepted, ApiError>),
    ForgotSent(Result<Accepted, ApiError>),
    Reset(Result<ResetOutcome, ApiError>),
    TableToken(Result<TableTokenView, ApiError>),
    LiveSession(Result<LiveSessionView, ApiError>),
    Overview(Result<OverviewView, ApiError>),
    CreditOffers(Result<CreditOffers, ApiError>),
    CheckoutCreated(Result<CheckoutCreated, ApiError>),
    Checkout(Result<CheckoutView, ApiError>),
    Funding(Result<FundingView, ApiError>),
    PaceSaved(Result<FundingView, ApiError>),
    Allocated(Result<FundingView, ApiError>),
    Statements {
        is_continuation: bool,
        result: Result<StatementsView, ApiError>,
    },
    AccountStats(Result<AccountStats, ApiError>),
    PlaySessions {
        is_continuation: bool,
        result: Result<PlaySessionsView, ApiError>,
    },
    Assets {
        is_continuation: bool,
        result: Result<AssetsView, ApiError>,
    },
    Settings(Result<SettingsView, ApiError>),
    ProfileSaved(Result<Accepted, ApiError>),
    EmailChangeSent(Result<Accepted, ApiError>),
    PasswordChanged(Result<SessionView, ApiError>),
    PreferencesSaved(Result<Accepted, ApiError>),
    /// Where the asked-for copy stands (`requested`, or `ready` when a repeat finds it prepared).
    ExportRequested(Result<ExportView, ApiError>),
    /// The prepared copy: its file name and text, to be handed to the browser to save.
    ExportDownloaded(Result<ExportDocumentView, ApiError>),
    Revoked(Result<RevokedView, ApiError>),
    Closed(Result<ClosedView, ApiError>),
    AdminSummary(Result<AdminSummary, ApiError>),
    AdminAccounts(Result<Vec<AdminAccountRow>, ApiError>),
    AdminAccount(Result<AdminAccountDetail, ApiError>),
    AdminAction(Result<AdminActionView, ApiError>),
    SuspensionRecord(Result<crate::wire::SuspensionRecordView, ApiError>),
    Disputes(Result<Vec<DisputeRow>, ApiError>),
    Reconciliation(Result<ReconciliationView, ApiError>),
    Providers(Result<Vec<ProviderRow>, ApiError>),
    ReviewQueue(Result<Vec<ReviewItem>, ApiError>),
    Audit(Result<Vec<AuditRow>, ApiError>),
    Dashboard(Result<DashboardView, ApiError>),
    PlayNow(Result<crate::wire_campaign::PlayNowView, ApiError>),
    CampaignSettings(Result<CampaignSettingsView, ApiError>),
    LauncherSettings(Result<crate::wire_campaign::LauncherSettingsView, ApiError>),
    StaffEnrolment(Result<crate::wire::StaffEnrolmentView, ApiError>),
    /// A staff code was accepted (set-up or second step).
    StaffAccepted(Result<Accepted, ApiError>),
    StaffList(Result<crate::wire::StaffView, ApiError>),
    AdminTables(Result<crate::wire::TableListView, ApiError>),
    AdminTable(Result<crate::wire::TableDetailView, ApiError>),
    JoinPending(Result<PendingInvitation, ApiError>),
    Campaign(Result<CampaignOverview, ApiError>),
    InvitationCreated(Result<InvitationCreated, ApiError>),
    Left(Result<Accepted, ApiError>),
    LobbyOpened(Result<LobbyOpened, ApiError>),
    Lobby(Result<LobbyView, ApiError>),
    GameLaunch(Result<crate::wire_campaign::GameLaunchView, ApiError>),
    /// The answer to an open-table or restart action: the table as it is after the action.
    Table(Result<crate::wire_campaign::GameLaunchView, ApiError>),
    /// The server's answer to `TableSeen`; the page does nothing with it.
    TableSeen(Result<Accepted, ApiError>),
    LobbyCancelled(Result<Accepted, ApiError>),
    JoinPreview(Result<InvitePreview, ApiError>),
    JoinHeld(Result<Accepted, ApiError>),
    Joined(Result<JoinAccepted, ApiError>),
    CodeRequested(Result<JoinRequested, ApiError>),
}

fn get(path: String) -> HttpRequest {
    HttpRequest {
        method: Method::Get,
        path,
        body: None,
        guard: Guard::None,
    }
}

fn send(method: Method, path: String, body: &impl Serialize) -> HttpRequest {
    HttpRequest {
        method,
        path,
        // These request types are plain strings, numbers and booleans; serialization cannot fail.
        body: Some(serde_json::to_string(body).unwrap_or_default()),
        guard: Guard::Csrf,
    }
}

fn post(path: String, body: &impl Serialize) -> HttpRequest {
    send(Method::Post, path, body)
}

fn post_empty(path: String) -> HttpRequest {
    HttpRequest {
        method: Method::Post,
        path,
        body: Some("{}".to_owned()),
        guard: Guard::Csrf,
    }
}

fn at(tail: &str) -> String {
    format!("{API_PREFIX}/{tail}")
}

/// Percent-encodes a query value (anything but unreserved characters).
fn encode_component(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// How long the browser waits for an answer before it counts as lost (plan 11: a mutation then
/// reads as an unknown outcome, a read as unavailable), unless `ApiCall::timeout_ms` says
/// otherwise.
pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;

impl ApiCall {
    /// How long the browser waits for this call, from sending it to having its whole answer. A
    /// table read and a table action are held to the page's stop-visibility figures
    /// (`state::STOP_VISIBLE_BOUND_MS`); the rest wait the default.
    pub fn timeout_ms(&self) -> u64 {
        match self {
            Self::GameLaunch { .. } => crate::state::READ_CLIENT_TIMEOUT_MS,
            Self::OpenTable { .. } | Self::RestartTable { .. } => {
                crate::state::ACTION_CLIENT_TIMEOUT_MS
            }
            _ => DEFAULT_TIMEOUT_MS,
        }
    }

    pub fn request(&self) -> HttpRequest {
        match self {
            Self::Integration(call) => call.request(),
            Self::Session => get(at("session")),
            Self::Operation => get(at("operation")),
            Self::SignUp(body) => post(at("sign-up"), body),
            Self::SignIn(body) => post(at("sign-in"), body),
            Self::SignOut => post_empty(at("sign-out")),
            Self::VerifyEmail(body) => post(at("verify-email"), body),
            Self::DevVerifyLink(body) => post(at("dev/verify-link"), body),
            Self::ResendVerification => post_empty(at("verify-email/resend")),
            Self::ForgotPassword(body) => post(at("password/forgot"), body),
            Self::ResetPassword(body) => post(at("password/reset"), body),
            Self::TableToken(body) => post(at("table-token"), body),
            Self::LiveSession(body) => post(at("live-session"), body),
            Self::Overview => get(at("overview")),
            Self::CreditOffers => get(at("credit/offers")),
            Self::CreateCheckout(body) => post(at("credit/checkouts"), body),
            Self::Checkout { checkout_id } => get(at(&format!("credit/checkouts/{checkout_id}"))),
            Self::Funding => get(at("funding")),
            Self::SetPace(body) => post(at("funding/pace"), body),
            Self::Allocate(body) => post(at("funding/allocate"), body),
            Self::Statements {
                cursor,
                filter,
                ranges,
            } => {
                let filter_name = match filter {
                    StatementFilter::All => "all",
                    StatementFilter::TopUps => "top_ups",
                    StatementFilter::Spend => "spend",
                };
                let mut path = format!("statements?filter={filter_name}");
                if let Some(cursor) = cursor {
                    path.push_str(&format!("&cursor={}", encode_component(cursor)));
                }
                // Present and empty is the empty period; absent is no dates.
                if let Some(ranges) = ranges {
                    let list: Vec<String> = ranges
                        .iter()
                        .map(|range| format!("{}-{}", range.from_ms, range.to_ms))
                        .collect();
                    path.push_str(&format!("&ranges={}", list.join(",")));
                }
                get(at(&path))
            }
            Self::AccountStats => get(at("account-stats")),
            Self::PlaySessions { cursor } => match cursor {
                None => get(at("play-sessions")),
                Some(cursor) => get(at(&format!(
                    "play-sessions?cursor={}",
                    encode_component(cursor)
                ))),
            },
            Self::Assets { kind, cursor } => {
                let mut path = "assets?".to_owned();
                if let Some(kind) = kind {
                    let name = match kind {
                        crate::wire::AssetKind::Portrait => "portrait",
                        crate::wire::AssetKind::Scene => "scene",
                        crate::wire::AssetKind::Music => "music",
                        crate::wire::AssetKind::Video => "video",
                    };
                    path.push_str(&format!("kind={name}&"));
                }
                if let Some(cursor) = cursor {
                    path.push_str(&format!("cursor={}", encode_component(cursor)));
                }
                get(at(&path))
            }
            Self::Settings => get(at("settings")),
            Self::SaveProfile(body) => post(at("settings/profile"), body),
            Self::ChangeEmail(body) => post(at("settings/email"), body),
            Self::ChangePassword(body) => post(at("settings/password"), body),
            Self::SavePreferences(body) => post(at("settings/preferences"), body),
            Self::RequestExport(body) => post(at("settings/export"), body),
            Self::DownloadExport(body) => post(at("settings/export/download"), body),
            Self::RevokeSession(body) => post(at("settings/sessions/revoke"), body),
            Self::RevokeOtherSessions => post_empty(at("settings/sessions/revoke-others")),
            Self::RevokeAllSessions => post_empty(at("settings/sessions/revoke-all")),
            Self::CloseAccount(body) => post(at("settings/close"), body),
            Self::AdminSummary => get(at("admin/summary")),
            Self::AdminAccounts {
                query,
                standing,
                verified,
                has_balance,
                sort,
            } => {
                let mut path = format!("admin/accounts?q={}", encode_component(query));
                if let Some(value) = standing {
                    path.push_str(&format!("&standing={}", encode_component(value)));
                }
                if let Some(value) = verified {
                    path.push_str(&format!("&verified={}", encode_component(value)));
                }
                if let Some(value) = has_balance {
                    path.push_str(&format!("&has_balance={}", encode_component(value)));
                }
                if let Some(value) = sort {
                    path.push_str(&format!("&sort={}", encode_component(value)));
                }
                get(at(&path))
            }
            Self::AdminAccount { account_id } => get(at(&format!("admin/accounts/{account_id}"))),
            Self::Refund(body) => post(at("admin/refunds"), body),
            Self::GoodwillCredit(body) => post(at("admin/credits"), body),
            Self::AdminSuspend {
                account_id,
                request,
            } => post(at(&format!("admin/accounts/{account_id}/suspend")), request),
            Self::AdminUnsuspend {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/unsuspend")),
                request,
            ),
            Self::AdminSignOutEverywhere {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/sign-out-everywhere")),
                request,
            ),
            Self::AdminResendLink {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/resend-link")),
                request,
            ),
            Self::AdminRevokeSession {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/sessions/revoke")),
                request,
            ),
            Self::AdminResetProfile {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/reset-profile")),
                request,
            ),
            Self::AdminDelete {
                account_id,
                request,
            } => post(at(&format!("admin/accounts/{account_id}/delete")), request),
            Self::AdminRestore {
                account_id,
                request,
            } => post(at(&format!("admin/accounts/{account_id}/restore")), request),
            Self::AdminDeleteChild {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/delete-child")),
                request,
            ),
            Self::AdminClearSignupFlag {
                account_id,
                request,
            } => post(
                at(&format!("admin/accounts/{account_id}/clear-signup-flag")),
                request,
            ),
            Self::SuspensionRecord { email } => post(
                at("admin/suspension-records/lookup"),
                &crate::wire::SuspensionRecordLookup {
                    email: email.clone(),
                },
            ),
            Self::EraseSuspensionRecord(body) => post(at("admin/suspension-records/erase"), body),
            Self::Disputes => get(at("admin/disputes")),
            Self::DisputeEvidence {
                dispute_id,
                request,
            } => post(
                at(&format!("admin/disputes/{dispute_id}/evidence")),
                request,
            ),
            Self::Reconciliation => get(at("admin/reconciliation")),
            Self::Providers => get(at("admin/providers")),
            Self::SwitchProvider {
                provider_id,
                switch,
                request,
            } => {
                let verb = match switch {
                    ProviderSwitch::Pause => "pause",
                    ProviderSwitch::Resume => "resume",
                };
                post(
                    at(&format!("admin/providers/{provider_id}/{verb}")),
                    request,
                )
            }
            Self::ReviewQueue => get(at("admin/review")),
            Self::DecideReview { item_id, request } => {
                post(at(&format!("admin/review/{item_id}/decision")), request)
            }
            Self::Audit => get(at("admin/audit")),
            Self::ReverseAction { audit_id, request } => {
                post(at(&format!("admin/audit/{audit_id}/reverse")), request)
            }
            Self::Dashboard => get(at("campaigns")),
            Self::PlayNow(request) => post(at("campaigns/play-now"), request),
            Self::CampaignSettings { campaign_id } => {
                get(at(&format!("campaigns/{campaign_id}/settings")))
            }
            Self::SaveCampaignSettings {
                campaign_id,
                request,
            } => send(
                Method::Put,
                at(&format!("campaigns/{campaign_id}/settings")),
                request,
            ),
            Self::StaffReveal(request) => post(at("staff/enrolment"), request),
            Self::StaffConfirm(request) => post(at("staff/enrolment/confirm"), request),
            Self::StaffSecondStep(request) => post(at("staff/second-step"), request),
            Self::StaffList => get(at("staff")),
            Self::AdminTables { health, query } => {
                let mut params: Vec<String> = Vec::new();
                if let Some(health) = health {
                    params.push(format!("health={}", health.query_value()));
                }
                if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    params.push(format!("q={}", encode_component(q)));
                }
                if params.is_empty() {
                    get(at("admin/tables"))
                } else {
                    get(at(&format!("admin/tables?{}", params.join("&"))))
                }
            }
            Self::AdminTable { session_id } => get(at(&format!("admin/tables/{session_id}"))),
            Self::AdminTableAction {
                session_id,
                action,
                request,
            } => post(
                at(&format!("admin/tables/{session_id}/{}", action.slug())),
                request,
            ),
            Self::LauncherSettings { campaign_id } => {
                get(at(&format!("campaigns/{campaign_id}/launcher-settings")))
            }
            Self::SaveLauncherSettings {
                campaign_id,
                settings,
            } => send(
                Method::Put,
                at(&format!("campaigns/{campaign_id}/launcher-settings")),
                settings,
            ),
            Self::JoinPending => get(at("join/pending")),
            Self::Campaign { campaign_id } => get(at(&format!("campaigns/{campaign_id}"))),
            Self::CreateInvitation {
                campaign_id,
                request,
            } => post(at(&format!("campaigns/{campaign_id}/invitations")), request),
            Self::RevokeInvitation {
                campaign_id,
                invitation_id,
                request,
            } => post(
                at(&format!(
                    "campaigns/{campaign_id}/invitations/{invitation_id}/revoke"
                )),
                request,
            ),
            Self::RotateCode {
                campaign_id,
                request,
            } => post(at(&format!("campaigns/{campaign_id}/code/rotate")), request),
            Self::DecideJoinRequest {
                campaign_id,
                request_id,
                decision: JoinDecision::Approve(body),
            } => post(
                at(&format!(
                    "campaigns/{campaign_id}/requests/{request_id}/approve"
                )),
                body,
            ),
            Self::DecideJoinRequest {
                campaign_id,
                request_id,
                decision: JoinDecision::Deny(body),
            } => post(
                at(&format!(
                    "campaigns/{campaign_id}/requests/{request_id}/deny"
                )),
                body,
            ),
            Self::LeaveCampaign {
                campaign_id,
                request,
            } => post(at(&format!("campaigns/{campaign_id}/leave")), request),
            Self::OpenLobby {
                campaign_id,
                request,
            } => post(at(&format!("campaigns/{campaign_id}/lobby")), request),
            Self::CancelLobby {
                session_id,
                request,
            } => post(at(&format!("sessions/{session_id}/lobby/cancel")), request),
            Self::Lobby { session_id } => get(at(&format!("sessions/{session_id}/lobby"))),
            Self::GameLaunch { session_id } => get(at(&format!("sessions/{session_id}/game"))),
            Self::OpenTable {
                session_id,
                request,
            } => post(at(&format!("sessions/{session_id}/open-table")), request),
            Self::RestartTable {
                session_id,
                request,
            } => post(at(&format!("sessions/{session_id}/restart")), request),
            Self::TableSeen {
                session_id,
                request,
            } => post(at(&format!("sessions/{session_id}/seen")), request),
            Self::ConsentHostFunding {
                session_id,
                request,
            } => post(
                at(&format!("sessions/{session_id}/lobby/funding/consent")),
                request,
            ),
            Self::JoinPreview(body) => post(at("join/preview"), body),
            Self::JoinHold(body) => post(at("join/hold"), body),
            Self::JoinAccept(body) => post(at("join/accept"), body),
            Self::CodeLookup(body) => post(at("join/code/lookup"), body),
            Self::CodeRequest(body) => post(at("join/code/request"), body),
        }
    }

    pub fn is_mutation(&self) -> bool {
        self.request().method != Method::Get
    }

    /// Reads the server's answer.
    pub fn decode(&self, status: u16, body: &str) -> Reply {
        let is_mutation = self.is_mutation();
        macro_rules! read {
            () => {
                decode(status, body, is_mutation)
            };
        }
        match self {
            Self::Integration(call) => Reply::Integration(call.decode(status, body)),
            Self::Session => Reply::Session(read!()),
            Self::Operation => Reply::Operation(read!()),
            Self::SignUp(_) => Reply::SignedUp(read!()),
            Self::SignIn(_) => Reply::SignedIn(read!()),
            Self::SignOut => Reply::SignedOut(read!()),
            Self::VerifyEmail(_) => Reply::Verified(read!()),
            Self::DevVerifyLink(_) => Reply::DevVerifyLink(read!()),
            Self::ResendVerification => Reply::Resent(read!()),
            Self::ForgotPassword(_) => Reply::ForgotSent(read!()),
            Self::ResetPassword(_) => Reply::Reset(read!()),
            Self::TableToken(_) => Reply::TableToken(read!()),
            Self::LiveSession(_) => Reply::LiveSession(read!()),
            Self::Overview => Reply::Overview(read!()),
            Self::CreditOffers => Reply::CreditOffers(read!()),
            Self::CreateCheckout(_) => Reply::CheckoutCreated(read!()),
            Self::Checkout { .. } => Reply::Checkout(read!()),
            Self::Funding => Reply::Funding(read!()),
            Self::SetPace(_) => Reply::PaceSaved(read!()),
            Self::Allocate(_) => Reply::Allocated(read!()),
            Self::Statements { cursor, .. } => Reply::Statements {
                is_continuation: cursor.is_some(),
                result: read!(),
            },
            Self::AccountStats => Reply::AccountStats(read!()),
            Self::PlaySessions { cursor } => Reply::PlaySessions {
                is_continuation: cursor.is_some(),
                result: read!(),
            },
            Self::Assets { cursor, .. } => Reply::Assets {
                is_continuation: cursor.is_some(),
                result: read!(),
            },
            Self::Settings => Reply::Settings(read!()),
            Self::SaveProfile(_) => Reply::ProfileSaved(read!()),
            Self::ChangeEmail(_) => Reply::EmailChangeSent(read!()),
            Self::ChangePassword(_) => Reply::PasswordChanged(read!()),
            Self::SavePreferences(_) => Reply::PreferencesSaved(read!()),
            Self::RequestExport(_) => Reply::ExportRequested(read!()),
            Self::DownloadExport(_) => Reply::ExportDownloaded(read!()),
            Self::RevokeSession(_) | Self::RevokeOtherSessions | Self::RevokeAllSessions => {
                Reply::Revoked(read!())
            }
            Self::CloseAccount(_) => Reply::Closed(read!()),
            Self::AdminSummary => Reply::AdminSummary(read!()),
            Self::AdminAccounts { .. } => Reply::AdminAccounts(read!()),
            Self::AdminAccount { .. } => Reply::AdminAccount(read!()),
            Self::Refund(_)
            | Self::GoodwillCredit(_)
            | Self::AdminSuspend { .. }
            | Self::AdminUnsuspend { .. }
            | Self::AdminSignOutEverywhere { .. }
            | Self::AdminResendLink { .. }
            | Self::AdminRevokeSession { .. }
            | Self::AdminResetProfile { .. }
            | Self::AdminDelete { .. }
            | Self::AdminRestore { .. }
            | Self::AdminDeleteChild { .. }
            | Self::AdminClearSignupFlag { .. }
            | Self::EraseSuspensionRecord(_)
            | Self::DisputeEvidence { .. }
            | Self::SwitchProvider { .. }
            | Self::DecideReview { .. }
            | Self::ReverseAction { .. }
            | Self::AdminTableAction { .. } => Reply::AdminAction(read!()),
            Self::SuspensionRecord { .. } => Reply::SuspensionRecord(read!()),
            Self::Disputes => Reply::Disputes(read!()),
            Self::Reconciliation => Reply::Reconciliation(read!()),
            Self::Providers => Reply::Providers(read!()),
            Self::ReviewQueue => Reply::ReviewQueue(read!()),
            Self::Audit => Reply::Audit(read!()),
            Self::Dashboard => Reply::Dashboard(read!()),
            Self::PlayNow(_) => Reply::PlayNow(read!()),
            Self::CampaignSettings { .. } | Self::SaveCampaignSettings { .. } => {
                Reply::CampaignSettings(read!())
            }
            Self::LauncherSettings { .. } | Self::SaveLauncherSettings { .. } => {
                Reply::LauncherSettings(read!())
            }
            Self::StaffReveal(_) => Reply::StaffEnrolment(read!()),
            Self::StaffConfirm(_) | Self::StaffSecondStep(_) => Reply::StaffAccepted(read!()),
            Self::StaffList => Reply::StaffList(read!()),
            Self::AdminTables { .. } => Reply::AdminTables(read!()),
            Self::AdminTable { .. } => Reply::AdminTable(read!()),
            Self::JoinPending => Reply::JoinPending(read!()),
            Self::Campaign { .. }
            | Self::RevokeInvitation { .. }
            | Self::RotateCode { .. }
            | Self::DecideJoinRequest { .. } => Reply::Campaign(read!()),
            Self::CreateInvitation { .. } => Reply::InvitationCreated(read!()),
            Self::LeaveCampaign { .. } => Reply::Left(read!()),
            Self::OpenLobby { .. } => Reply::LobbyOpened(read!()),
            Self::CancelLobby { .. } => Reply::LobbyCancelled(read!()),
            Self::GameLaunch { .. } => Reply::GameLaunch(read!()),
            Self::OpenTable { .. } | Self::RestartTable { .. } => Reply::Table(read!()),
            Self::TableSeen { .. } => Reply::TableSeen(read!()),
            Self::Lobby { .. } | Self::ConsentHostFunding { .. } => Reply::Lobby(read!()),
            Self::JoinPreview(_) | Self::CodeLookup(_) => Reply::JoinPreview(read!()),
            Self::JoinHold(_) => Reply::JoinHeld(read!()),
            Self::JoinAccept(_) => Reply::Joined(read!()),
            Self::CodeRequest(_) => Reply::CodeRequested(read!()),
        }
    }

    /// The reply for a request that never got an answer (network failure or deadline).
    pub fn lost(&self) -> Reply {
        let error = ApiError::of(if self.is_mutation() {
            ErrorCode::UnknownOutcome
        } else {
            ErrorCode::Unavailable
        });
        let body = serde_json::to_string(&error).unwrap_or_default();
        self.decode(0, &body)
    }
}

fn decode<T: DeserializeOwned>(status: u16, body: &str, is_mutation: bool) -> Result<T, ApiError> {
    if (200..300).contains(&status) {
        return serde_json::from_str(body).map_err(|_| {
            ApiError::of(if is_mutation {
                ErrorCode::UnknownOutcome
            } else {
                ErrorCode::Unavailable
            })
        });
    }
    if let Ok(error) = serde_json::from_str::<ApiError>(body) {
        return Err(error);
    }
    Err(ApiError::of(match status {
        401 => ErrorCode::SignedOut,
        403 => ErrorCode::Forbidden,
        404 => ErrorCode::NotFound,
        429 => ErrorCode::Throttled,
        _ if is_mutation => ErrorCode::UnknownOutcome,
        _ => ErrorCode::Unavailable,
    }))
}

#[cfg(test)]
mod api_tests;
