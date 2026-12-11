//! The app's whole state and the one function that changes it.
//!
//! `update` takes a message (an intent from the screen, an edited field, a reply, a timer) and
//! returns effects as values; the wasm runtime performs them. Every reply carries the generation
//! it was requested under, and navigation starts a new generation, so a late reply for a screen the
//! person has left changes nothing (coding style 7, stale completions). The server decides every
//! permission; routing here only picks which screen to show (decision 28).

mod admin_flow;
mod auth_flow;
mod campaign_flow;
mod customer_flow;
mod integration_flow;
mod launcher_flow;
mod staff_flow;
mod table_flow;
pub use integration_flow::{
    IntegrationField, IntegrationIntent, IntegrationScreen, SharingScreen, TokensScreen,
};

pub use admin_flow::{
    AccountScreen, ActionTarget, AdminScreen, AuditScreen, CreditGrantForm, ReasonAction,
    RecordsScreen, RefundForm, ReverseForm, RowsScreen, SearchScreen, StaffActionForm,
    StaffActionKind, TableActionForm, TableDetailScreen, TablesScreen,
};
pub use auth_flow::{ForgotForm, ResetForm, SignInForm, SignUpForm, VerifyConfirm, VerifyPending};
pub use campaign_flow::{
    CampaignScreen, CampaignSettingsScreen, JoinScreen, LobbyScreen, RequestDecision,
};
pub use customer_flow::{
    AllocateEdit, AmountChoice, AssetsScreen, CHECKOUT_POLL_DELAYS_MS, CreditForm, CreditReturn,
    DashboardScreen, EXPORT_POLL_DELAYS_MS, ExportDownload, FundingScreen, MAXIMUM_STATEMENT_LINES,
    PaceEdit, PlaySessionsScreen, RangeError, SettingsScreen, StatementsScreen,
};
pub use launcher_flow::{LIVE_FIELDS, LauncherForm, LauncherNewScreen};
pub use staff_flow::{SecondStepForm, StaffEnrolScreen};
pub use table_flow::{
    ACTION_CLIENT_TIMEOUT_MS, ACTION_DEADLINE_MS, GIVE_UP_MS, PendingTableAction, PlayScreen,
    READ_CLIENT_TIMEOUT_MS, READ_DEADLINE_MS, ReplayBlock, SLOW_START_POLLS, STALE_LINK_MS,
    STOP_VISIBLE_BOUND_MS, STOP_VISIBLE_WITH_ACTION_BOUND_MS, TableSync,
};

use crate::{
    api::{ApiCall, Reply},
    route::{Audience, Route},
    wire::{AccountView, ApiError, ErrorCode, LiveSessionView, OperationView, SessionView},
};

/// A value loaded from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remote<T> {
    Loading,
    Ready(T),
    Failed(ApiError),
}

impl<T> Remote<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Loading | Self::Failed(_) => None,
        }
    }

    fn from_result(result: Result<T, ApiError>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

/// A form's send state. A refused form keeps what the person typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    Idle,
    Sending,
    Refused(ApiError),
}

impl Submit {
    pub fn is_sending(self) -> bool {
        self == Self::Sending
    }

    pub fn error(self) -> Option<ApiError> {
        match self {
            Self::Refused(error) => Some(error),
            Self::Idle | Self::Sending => None,
        }
    }
}

/// A one-time message shown at the top of the next screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    SignInToContinue,
    SessionEnded,
    EmailVerified,
    /// Signing out could not be confirmed; the person may still be signed in.
    SignOutFailed,
    PasswordChanged,
    AccountClosed {
        delete_after_ms: u64,
    },
}

/// What the person asked for by clicking or submitting.
#[derive(Clone, PartialEq, Eq)]
pub enum Intent {
    Integration(IntegrationIntent),
    Go(Route),
    /// Load the current screen again after a failure.
    Retry,
    Submit(Form),
    SignOut,
    UseDevSignIn(usize),
    /// Development outbox only: opens the latest verification link for the pending email.
    OpenDevVerifyLink,
    /// Mints a signed account token and navigates into the live player view (`/play`).
    EnterLivePlay,
    /// Starts (or refreshes) an isolated live game session with session-scoped TV and player URLs.
    StartLiveSession {
        session_id: Option<String>,
        adventure_id: Option<String>,
    },
    ResendVerification,
    ChooseAmount(u32),
    /// The way to pay the customer chose (`PaymentMethod::id`).
    ChooseMethod(String),
    /// Give up a locked payment attempt and choose again, with a fresh operation.
    StartOver,
    ChooseCustomAmount,
    EditPace {
        campaign_id: String,
    },
    EditAllocation {
        session_id: String,
    },
    CancelEdit,
    LoadOlderStatements,
    LoadOlderPlaySessions,
    LoadOlderAssets,
    RevokeOtherSessions,
    RevokeAllSessions,
    RevokeSession {
        session_id: String,
    },
    DownloadStatementsCsv,
    SetStatementFilter(crate::wire::StatementFilter),
    ClearStatementFilters,
    SetAssetKind(Option<crate::wire::AssetKind>),
    SelectAdminTab(crate::wire::AdminTab),
    SetAdminStanding(String),
    SetAdminVerified(String),
    SetAdminHasBalance(String),
    SetAdminSort(String),
    ChooseLot {
        lot_id: String,
    },
    OpenAction(ActionTarget),
    /// Opens the confirm step of a staff action on the account page.
    OpenStaffAction(StaffActionKind),
    /// Opens the confirm step of a reverse on one audit row (`planning/admin-controls.md` 13).
    OpenReverse(String),
    AcceptPendingInvitation,
    AcceptInvitation,
    /// Remember the invitation on the server (the join cookie), then go to sign in or sign up.
    HoldInvitation {
        then: Route,
    },
    /// Ask the host to approve a room-code request.
    AskToJoin,
    ClearCodeLookup,
    /// Open the inline camera QR scanner on `/app/join`.
    OpenQrScanner,
    /// Close the inline camera QR scanner and stop its camera tracks.
    CancelQrScanner,
    CreateInvitation(crate::wire_campaign::InvitationKind),
    RevokeInvitation {
        invitation_id: String,
    },
    RotateCode,
    DecideRequest {
        request_id: String,
        decision: RequestDecision,
    },
    AskLeave,
    LeaveCampaign,
    OpenLobby,
    PlayNow,
    /// Play now with this catalog adventure instead of the default.
    PlayAdventure(String),
    /// Close the open unstarted table and start this catalog adventure.
    ReplaceTableWith(String),
    CancelLobby,
    CopyText(String),
    /// Open (or wake) the table from the session page.
    OpenTable,
    /// Restart the table from the session page.
    RestartTable,
    /// Replay the table action whose answer was lost.
    CheckAgain,
    /// Drop, on this device only, a table action another account started here.
    DismissOtherAccountAction,
    /// A link that opens the game launcher's Play now tab with this key was used: the key is kept
    /// on this device for that tab, and the next link gets a fresh one.
    LauncherOpened(String),
    /// The footer's language picker: the same choice as `?lang=`, kept for the browser session.
    ChooseLanguage(crate::copy::Lang),
    /// Filter live tables by health (`None` shows every health).
    ChooseTableHealth(Option<crate::wire::TableHealth>),
    /// Refresh the live tables list or detail now.
    RefreshTables,
    /// Open a staff action confirm step on a live table.
    OpenTableAction(crate::wire::TableAction),
}

impl std::fmt::Debug for Intent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Integration(inner) => formatter.debug_tuple("Integration").field(inner).finish(),
            Self::Go(route) => formatter.debug_tuple("Go").field(route).finish(),
            Self::Retry => formatter.write_str("Retry"),
            Self::Submit(form) => formatter.debug_tuple("Submit").field(form).finish(),
            Self::SignOut => formatter.write_str("SignOut"),
            Self::UseDevSignIn(index) => {
                formatter.debug_tuple("UseDevSignIn").field(index).finish()
            }
            Self::OpenDevVerifyLink => formatter.write_str("OpenDevVerifyLink"),
            Self::EnterLivePlay => formatter.write_str("EnterLivePlay"),
            Self::StartLiveSession {
                session_id,
                adventure_id,
            } => formatter
                .debug_struct("StartLiveSession")
                .field("session_id", session_id)
                .field("adventure_id", adventure_id)
                .finish(),
            Self::ResendVerification => formatter.write_str("ResendVerification"),
            Self::ChooseAmount(cents) => {
                formatter.debug_tuple("ChooseAmount").field(cents).finish()
            }
            Self::ChooseMethod(method) => {
                formatter.debug_tuple("ChooseMethod").field(method).finish()
            }
            Self::StartOver => formatter.write_str("StartOver"),
            Self::ChooseCustomAmount => formatter.write_str("ChooseCustomAmount"),
            Self::EditPace { campaign_id } => formatter
                .debug_struct("EditPace")
                .field("campaign_id", campaign_id)
                .finish(),
            Self::EditAllocation { session_id } => formatter
                .debug_struct("EditAllocation")
                .field("session_id", session_id)
                .finish(),
            Self::CancelEdit => formatter.write_str("CancelEdit"),
            Self::LoadOlderStatements => formatter.write_str("LoadOlderStatements"),
            Self::LoadOlderPlaySessions => formatter.write_str("LoadOlderPlaySessions"),
            Self::LoadOlderAssets => formatter.write_str("LoadOlderAssets"),
            Self::RevokeOtherSessions => formatter.write_str("RevokeOtherSessions"),
            Self::RevokeAllSessions => formatter.write_str("RevokeAllSessions"),
            Self::RevokeSession { session_id } => formatter
                .debug_struct("RevokeSession")
                .field("session_id", session_id)
                .finish(),
            Self::DownloadStatementsCsv => formatter.write_str("DownloadStatementsCsv"),
            Self::SetStatementFilter(filter) => formatter
                .debug_tuple("SetStatementFilter")
                .field(filter)
                .finish(),
            Self::ClearStatementFilters => formatter.write_str("ClearStatementFilters"),
            Self::SetAssetKind(kind) => formatter.debug_tuple("SetAssetKind").field(kind).finish(),
            Self::SelectAdminTab(tab) => {
                formatter.debug_tuple("SelectAdminTab").field(tab).finish()
            }
            Self::SetAdminStanding(val) => formatter
                .debug_tuple("SetAdminStanding")
                .field(val)
                .finish(),
            Self::SetAdminVerified(val) => formatter
                .debug_tuple("SetAdminVerified")
                .field(val)
                .finish(),
            Self::SetAdminHasBalance(val) => formatter
                .debug_tuple("SetAdminHasBalance")
                .field(val)
                .finish(),
            Self::SetAdminSort(val) => formatter.debug_tuple("SetAdminSort").field(val).finish(),
            Self::ChooseLot { lot_id } => formatter
                .debug_struct("ChooseLot")
                .field("lot_id", lot_id)
                .finish(),
            Self::OpenAction(target) => formatter.debug_tuple("OpenAction").field(target).finish(),
            Self::OpenStaffAction(kind) => formatter
                .debug_tuple("OpenStaffAction")
                .field(kind)
                .finish(),
            Self::OpenReverse(id) => formatter.debug_tuple("OpenReverse").field(id).finish(),
            Self::AcceptPendingInvitation => formatter.write_str("AcceptPendingInvitation"),
            Self::AcceptInvitation => formatter.write_str("AcceptInvitation"),
            Self::HoldInvitation { then } => formatter
                .debug_struct("HoldInvitation")
                .field("then", then)
                .finish(),
            Self::AskToJoin => formatter.write_str("AskToJoin"),
            Self::ClearCodeLookup => formatter.write_str("ClearCodeLookup"),
            Self::OpenQrScanner => formatter.write_str("OpenQrScanner"),
            Self::CancelQrScanner => formatter.write_str("CancelQrScanner"),
            Self::CreateInvitation(kind) => formatter
                .debug_tuple("CreateInvitation")
                .field(kind)
                .finish(),
            Self::RevokeInvitation { invitation_id } => formatter
                .debug_struct("RevokeInvitation")
                .field("invitation_id", invitation_id)
                .finish(),
            Self::RotateCode => formatter.write_str("RotateCode"),
            Self::DecideRequest {
                request_id,
                decision,
            } => formatter
                .debug_struct("DecideRequest")
                .field("request_id", request_id)
                .field("decision", decision)
                .finish(),
            Self::AskLeave => formatter.write_str("AskLeave"),
            Self::LeaveCampaign => formatter.write_str("LeaveCampaign"),
            Self::OpenLobby => formatter.write_str("OpenLobby"),
            Self::PlayNow => formatter.write_str("PlayNow"),
            Self::PlayAdventure(id) => formatter.debug_tuple("PlayAdventure").field(id).finish(),
            Self::ReplaceTableWith(id) => {
                formatter.debug_tuple("ReplaceTableWith").field(id).finish()
            }
            Self::CancelLobby => formatter.write_str("CancelLobby"),
            Self::CopyText(_) => formatter
                .debug_tuple("CopyText")
                .field(&"[redacted]")
                .finish(),
            Self::OpenTable => formatter.write_str("OpenTable"),
            Self::RestartTable => formatter.write_str("RestartTable"),
            Self::CheckAgain => formatter.write_str("CheckAgain"),
            Self::DismissOtherAccountAction => formatter.write_str("DismissOtherAccountAction"),
            Self::LauncherOpened(key) => {
                formatter.debug_tuple("LauncherOpened").field(key).finish()
            }
            Self::ChooseLanguage(lang) => {
                formatter.debug_tuple("ChooseLanguage").field(lang).finish()
            }
            Self::ChooseTableHealth(health) => formatter
                .debug_tuple("ChooseTableHealth")
                .field(health)
                .finish(),
            Self::RefreshTables => formatter.write_str("RefreshTables"),
            Self::OpenTableAction(action) => formatter
                .debug_tuple("OpenTableAction")
                .field(action)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    SignUp,
    SignIn,
    VerifyEmail,
    Forgot,
    Reset,
    Credit,
    Pace,
    Allocate,
    Profile,
    ChangeEmail,
    ChangePassword,
    Preferences,
    Export,
    ExportDownload,
    Close,
    Search,
    Refund,
    Goodwill,
    Action,
    /// The account page's staff action confirm step.
    StaffAction,
    /// The suspension records page: look up one address.
    SuspensionLookup,
    /// The suspension records page: erase the record that was found.
    SuspensionErase,
    /// The audit log's reverse confirm step.
    Reverse,
    CampaignSettings,
    CodeLookup,
    /// The staff authenticator's first code.
    StaffConfirm,
    /// This sign-in's staff second step.
    StaffSecondStep,
    /// The game launcher's settings (campaign settings and launcher settings, saved together).
    LauncherSettings,
    /// Live tables search/filter form.
    TableSearch,
    /// Live table staff action confirm form (Restart, Stop now, Close).
    TableAction,
}

/// Every editable field. The DOM carries `name()`; nothing else identifies a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Integration(IntegrationField),
    Email,
    Password,
    Confirmation,
    IsAdult,
    AcceptsTerms,
    CustomAmount,
    PacePreset,
    CustomCeiling,
    DisplayName,
    ClosePassword,
    CloseUnderstood,
    SearchQuery,
    RefundAmount,
    RefundReason,
    CreditAmount,
    CreditReason,
    SupportCase,
    ActionReason,
    StaffActionReason,
    StaffActionSendReset,
    StaffActionClearDisplayName,
    StaffActionResetEmailPreferences,
    StaffActionHoldPortraits,
    StaffActionRequestedOn,
    StaffActionConfirmChild,
    SuspensionEmail,
    SuspensionEraseReason,
    /// The audit log's reverse confirm step (its code is `StaffCode`).
    ReverseReason,
    CoHostsCanInvite,
    CoHostsCanStart,
    CoHostsCanExport,
    JoinModeChoice,
    FundingChoice,
    PairingCode,
    RoomCode,
    AllocateAmount,
    AllocateConsent,
    NewEmail,
    CurrentPassword,
    EmailPassword,
    ExportPassword,
    ProductNews,
    SessionReminders,
    StatementFrom,
    StatementTo,
    AssetKindFilter,
    // The game launcher's settings.
    ContentRatingChoice,
    Storyteller,
    StoryMemory,
    NarrationVoices,
    Music,
    TalkToCharacters,
    ChoiceHints,
    ScenePictures,
    PictureQualityChoice,
    SceneVideo,
    ToneChoice,
    Humour,
    ViolenceChoice,
    NoviceHelp,
    Lines,
    Veils,
    /// The staff two-step code (second step and set-up).
    StaffCode,
    /// Search live tables by exact session id, campaign, or host.
    TableSearch,
    /// Reason for a staff action on a live table.
    TableActionReason,
}

const FIELDS: [Field; 65] = [
    Field::Email,
    Field::Password,
    Field::Confirmation,
    Field::IsAdult,
    Field::AcceptsTerms,
    Field::CustomAmount,
    Field::PacePreset,
    Field::CustomCeiling,
    Field::DisplayName,
    Field::ClosePassword,
    Field::CloseUnderstood,
    Field::SearchQuery,
    Field::RefundAmount,
    Field::RefundReason,
    Field::CreditAmount,
    Field::CreditReason,
    Field::SupportCase,
    Field::ActionReason,
    Field::StaffActionReason,
    Field::StaffActionSendReset,
    Field::StaffActionClearDisplayName,
    Field::StaffActionResetEmailPreferences,
    Field::StaffActionHoldPortraits,
    Field::StaffActionRequestedOn,
    Field::StaffActionConfirmChild,
    Field::SuspensionEmail,
    Field::SuspensionEraseReason,
    Field::ReverseReason,
    Field::CoHostsCanInvite,
    Field::CoHostsCanStart,
    Field::CoHostsCanExport,
    Field::JoinModeChoice,
    Field::FundingChoice,
    Field::PairingCode,
    Field::RoomCode,
    Field::AllocateAmount,
    Field::AllocateConsent,
    Field::NewEmail,
    Field::CurrentPassword,
    Field::EmailPassword,
    Field::ExportPassword,
    Field::ProductNews,
    Field::SessionReminders,
    Field::StatementFrom,
    Field::StatementTo,
    Field::AssetKindFilter,
    Field::ContentRatingChoice,
    Field::Storyteller,
    Field::StoryMemory,
    Field::NarrationVoices,
    Field::Music,
    Field::TalkToCharacters,
    Field::ChoiceHints,
    Field::ScenePictures,
    Field::PictureQualityChoice,
    Field::SceneVideo,
    Field::ToneChoice,
    Field::Humour,
    Field::ViolenceChoice,
    Field::NoviceHelp,
    Field::Lines,
    Field::Veils,
    Field::StaffCode,
    Field::TableSearch,
    Field::TableActionReason,
];

impl Field {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Password => "password",
            Self::Confirmation => "confirmation",
            Self::IsAdult => "is-adult",
            Self::AcceptsTerms => "accepts-terms",
            Self::CustomAmount => "custom-amount",
            Self::PacePreset => "pace-preset",
            Self::CustomCeiling => "custom-ceiling",
            Self::DisplayName => "display-name",
            Self::ClosePassword => "close-password",
            Self::CloseUnderstood => "close-understood",
            Self::SearchQuery => "search-query",
            Self::RefundAmount => "refund-amount",
            Self::RefundReason => "refund-reason",
            Self::CreditAmount => "credit-amount",
            Self::CreditReason => "credit-reason",
            Self::SupportCase => "support-case",
            Self::ActionReason => "action-reason",
            Self::StaffActionReason => "staff-action-reason",
            Self::StaffActionSendReset => "staff-action-send-reset",
            Self::StaffActionClearDisplayName => "staff-action-clear-display-name",
            Self::StaffActionResetEmailPreferences => "staff-action-reset-email-preferences",
            Self::StaffActionHoldPortraits => "staff-action-hold-portraits",
            Self::StaffActionRequestedOn => "staff-action-requested-on",
            Self::StaffActionConfirmChild => "staff-action-confirm-child",
            Self::SuspensionEmail => "suspension-email",
            Self::SuspensionEraseReason => "suspension-erase-reason",
            Self::ReverseReason => "reverse-reason",
            Self::CoHostsCanInvite => "co-hosts-can-invite",
            Self::CoHostsCanStart => "co-hosts-can-start",
            Self::CoHostsCanExport => "co-hosts-can-export",
            Self::JoinModeChoice => "join-mode",
            Self::FundingChoice => "funding",
            Self::PairingCode => "pairing-code",
            Self::RoomCode => "room-code",
            Self::AllocateAmount => "allocate-amount",
            Self::AllocateConsent => "allocate-consent",
            Self::NewEmail => "new-email",
            Self::CurrentPassword => "current-password",
            Self::EmailPassword => "email-password",
            Self::ExportPassword => "export-password",
            Self::ProductNews => "product-news",
            Self::SessionReminders => "session-reminders",
            Self::StatementFrom => "statement-from",
            Self::StatementTo => "statement-to",
            Self::AssetKindFilter => "asset-kind",
            Self::ContentRatingChoice => "content-rating",
            Self::Storyteller => "storyteller",
            Self::StoryMemory => "story-memory",
            Self::NarrationVoices => "narration-voices",
            Self::Music => "music",
            Self::TalkToCharacters => "talk-to-characters",
            Self::ChoiceHints => "choice-hints",
            Self::ScenePictures => "scene-pictures",
            Self::PictureQualityChoice => "picture-quality",
            Self::SceneVideo => "scene-video",
            Self::ToneChoice => "tone",
            Self::Humour => "humour",
            Self::ViolenceChoice => "violence",
            Self::NoviceHelp => "novice-help",
            Self::Lines => "lines",
            Self::Veils => "veils",
            Self::StaffCode => "staff-code",
            Self::TableSearch => "table-search",
            Self::TableActionReason => "table-action-reason",
            Self::Integration(field) => field.name(),
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        FIELDS
            .into_iter()
            .chain(IntegrationField::ALL.map(Field::Integration))
            .find(|field| field.name() == name)
    }
}

/// Which of a screen's forms an issued operation id belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationSlot {
    Primary,
    Secondary,
    /// The account page's data export, apart from the other forms: a copy that was delivered is
    /// asked for again under the same operation id, so saving the profile must not replace it.
    Export,
    /// The console account page's staff action, apart from its refund and credit forms.
    StaffAction,
    /// The console suspension records page's erase form, apart from its lookup.
    Records,
}

// One message per user or network event, moved once into `Model::update`; see `Reply`.
#[allow(clippy::large_enum_variant, reason = "one message per event")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// The page loaded at this location; the viewer's zone is this many minutes east of UTC.
    Started {
        route: Route,
        offset_east_minutes: i32,
    },
    /// Back or forward in the browser.
    LocationChanged(Route),
    /// The browser's clocks, sent just before each reply and timer: the wall clock (`Date.now()`),
    /// so deadlines can say "overdue", and the page's monotonic clock (`performance.now()`), which
    /// a change of the device's time never moves, for the page's own timers.
    Clock {
        now_ms: u64,
        elapsed_ms: u64,
    },
    Intent(Intent),
    Edit(Field, String),
    Toggle(Field, bool),
    Replied {
        generation: u64,
        reply: Reply,
    },
    OperationIssued {
        generation: u64,
        slot: OperationSlot,
        result: Result<OperationView, ApiError>,
    },
    /// A delay the app asked for has passed.
    TimerFired {
        generation: u64,
    },
    /// The checkout attempt the browser kept (operation id and amount in cents), if any.
    Recalled(Option<PendingCheckout>),
    /// The table action the tab kept across a reload, if it was for this session.
    /// Whether the tab kept the table action asked of it (`Effect::RememberTableAction`).
    TableActionKept {
        session_id: String,
        is_kept: bool,
    },
    TableActionRecalled {
        session_id: String,
        /// The kept action of the signed-in account, if there is one for this table.
        own: Option<PendingTableAction>,
        /// Another account on this device kept an action for this table too.
        has_other_account: bool,
    },
    /// Whether the launcher tab's key is the one this device's dashboard kept (`CheckLauncherKey`).
    LauncherKeyChecked {
        operation: String,
        is_kept: bool,
    },
    /// The language of the sign-in screens, chosen by `?lang=` or kept from earlier in the session.
    LanguageChosen(crate::copy::Lang),
    /// The browser would not start the navigation to the payment page: the form is retryable.
    LeaveRefused,
    /// The download link of `Effect::DownloadFile` was (or could not be) prepared and clicked. The
    /// browser says nothing about whether it then saved the file, so this is all the page learns.
    FileSaveAttempted {
        is_started: bool,
    },
    /// The browser would not keep, read back or drop the checkout attempt (storage refused or the
    /// kept text was unreadable): a reload cannot be trusted to resume it.
    ReferenceNotKept,
    /// Result or error from the inline camera QR scanner on `/app/join`.
    QrScanOutcome {
        generation: u64,
        outcome: crate::qr_scan::QrScanOutcome,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    /// The screen's `h1`, after navigation (screen readers hear the new screen).
    Heading,
    /// The error summary, after a refused form.
    ErrorSummary,
    /// The one-time notice at the top of the page.
    Notice,
    /// The heading of a confirm step that just opened (a console staff action).
    Dialog,
    /// The ready live session controls (TV link, player handset link, copyable join link).
    LiveSession,
}

/// A checkout attempt the browser keeps while its outcome is unknown: enough to resume the same
/// operation with the same amount and the way to pay the customer chose, for the same person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCheckout {
    pub operation: String,
    pub amount_cents: u32,
    /// The way to pay chosen (`PaymentMethod::id`), when more than one was offered.
    pub method: Option<String>,
    /// Who the attempt belongs to (the signed-in email), so another person in the same tab never
    /// resumes it.
    pub account: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Effect {
    Api {
        generation: u64,
        call: ApiCall,
    },
    IssueOperation {
        generation: u64,
        slot: OperationSlot,
    },
    PushUrl(String),
    ReplaceUrl(String),
    /// Leave the app for this address (the hosted checkout page).
    Leave(String),
    /// Abort every request still in flight and clear timers (navigation).
    CancelPending,
    /// Keep this checkout attempt in the browser until its outcome is known, so a reload resumes
    /// the same operation (and so the same server-side checkout) instead of starting another.
    Remember {
        attempt: PendingCheckout,
    },
    /// Drop the kept checkout attempt: its outcome is known. With `checkout`, only an attempt
    /// bound to exactly that checkout is dropped, so resolving one return never erases another
    /// attempt; without, whichever is kept (the attempt just refused for good).
    Forget {
        checkout: Option<String>,
    },
    /// Tie the kept checkout attempt to the checkout the server issued for it, so a return for
    /// that checkout (and no other) finds it.
    Bind {
        checkout: String,
    },
    /// Read the kept checkout attempt back (`Msg::Recalled`). With `checkout`, only an attempt
    /// bound to that checkout comes back; without, whichever attempt is kept.
    Recall {
        checkout: Option<String>,
    },
    /// Keep this table action in the tab until its answer is known (it may have been lost).
    RememberTableAction {
        session_id: String,
        pending: PendingTableAction,
    },
    /// The session page's one poll timer: start it, cancelling the one armed before.
    PollAfter {
        generation: u64,
        delay_ms: u32,
    },
    /// Cancel the session page's poll timer: nothing more is due.
    CancelPoll,
    /// Drop the kept table action: its outcome is known.
    ForgetTableAction {
        session_id: String,
        account: String,
    },
    /// Drop the table actions other accounts kept on this device (never sent to the server).
    ForgetOtherAccountActions {
        session_id: String,
        keep_account: String,
    },
    /// Read the kept table actions back (`Msg::TableActionRecalled`): this account's own, and
    /// whether another account kept one.
    RecallTableAction {
        session_id: String,
        account: String,
    },
    /// Keep this Play now key on the device (shared by its tabs) for the launcher tab it opens.
    KeepLauncherKey(String),
    /// Whether this key is the one the dashboard kept (`Msg::LauncherKeyChecked`): only then does
    /// the launcher tab press Play now by itself.
    CheckLauncherKey(String),
    After {
        generation: u64,
        delay_ms: u32,
    },
    Focus(FocusTarget),
    Title(String),
    /// Put this text on the clipboard (the once-shown invitation link).
    CopyText(String),
    CopySecret(crate::wire_integration::SecretReveal),
    /// Set `<html lang>` to this language.
    SetLanguage(crate::copy::Lang),
    /// Keep the chosen language for the rest of the browser session.
    RememberLanguage(crate::copy::Lang),
    /// Hand a text file to the browser through a clicked download link (the statements CSV, the
    /// account data export). The page learns only whether the link was prepared and clicked
    /// (`Msg::FileSaveAttempted`), never whether a file was saved.
    DownloadFile {
        filename: String,
        content: String,
    },
    /// Start the inline camera QR scanner on `/app/join`.
    StartQrScanner {
        generation: u64,
    },
    /// Stop the inline camera QR scanner and release all camera tracks.
    StopQrScanner,
}

impl std::fmt::Debug for Effect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Api { generation, call } => formatter
                .debug_struct("Api")
                .field("generation", generation)
                .field("call", call)
                .finish(),
            Self::IssueOperation { generation, slot } => formatter
                .debug_struct("IssueOperation")
                .field("generation", generation)
                .field("slot", slot)
                .finish(),
            Self::PushUrl(url) => formatter.debug_tuple("PushUrl").field(url).finish(),
            Self::ReplaceUrl(url) => formatter.debug_tuple("ReplaceUrl").field(url).finish(),
            Self::Leave(url) => {
                let redacted = url.split_once('#').map_or(url.as_str(), |(base, _)| base);
                formatter.debug_tuple("Leave").field(&redacted).finish()
            }
            Self::CancelPending => formatter.write_str("CancelPending"),
            Self::Remember { attempt } => formatter
                .debug_struct("Remember")
                .field("attempt", attempt)
                .finish(),
            Self::Forget { checkout } => formatter
                .debug_struct("Forget")
                .field("checkout", checkout)
                .finish(),
            Self::Bind { checkout } => formatter
                .debug_struct("Bind")
                .field("checkout", checkout)
                .finish(),
            Self::Recall { checkout } => formatter
                .debug_struct("Recall")
                .field("checkout", checkout)
                .finish(),
            Self::RememberTableAction {
                session_id,
                pending,
            } => formatter
                .debug_struct("RememberTableAction")
                .field("session_id", session_id)
                .field("pending", pending)
                .finish(),
            Self::PollAfter {
                generation,
                delay_ms,
            } => formatter
                .debug_struct("PollAfter")
                .field("generation", generation)
                .field("delay_ms", delay_ms)
                .finish(),
            Self::CancelPoll => formatter.write_str("CancelPoll"),
            Self::ForgetTableAction {
                session_id,
                account,
            } => formatter
                .debug_struct("ForgetTableAction")
                .field("session_id", session_id)
                .field("account", account)
                .finish(),
            Self::ForgetOtherAccountActions {
                session_id,
                keep_account,
            } => formatter
                .debug_struct("ForgetOtherAccountActions")
                .field("session_id", session_id)
                .field("keep_account", keep_account)
                .finish(),
            Self::RecallTableAction {
                session_id,
                account,
            } => formatter
                .debug_struct("RecallTableAction")
                .field("session_id", session_id)
                .field("account", account)
                .finish(),
            Self::KeepLauncherKey(key) => {
                formatter.debug_tuple("KeepLauncherKey").field(key).finish()
            }
            Self::CheckLauncherKey(key) => formatter
                .debug_tuple("CheckLauncherKey")
                .field(key)
                .finish(),
            Self::After {
                generation,
                delay_ms,
            } => formatter
                .debug_struct("After")
                .field("generation", generation)
                .field("delay_ms", delay_ms)
                .finish(),
            Self::Focus(target) => formatter.debug_tuple("Focus").field(target).finish(),
            Self::Title(title) => formatter.debug_tuple("Title").field(title).finish(),
            Self::CopyText(_) => formatter
                .debug_tuple("CopyText")
                .field(&"[redacted]")
                .finish(),
            Self::CopySecret(secret) => formatter.debug_tuple("CopySecret").field(secret).finish(),
            Self::SetLanguage(lang) => formatter.debug_tuple("SetLanguage").field(lang).finish(),
            Self::RememberLanguage(lang) => formatter
                .debug_tuple("RememberLanguage")
                .field(lang)
                .finish(),
            Self::DownloadFile { filename, content } => formatter
                .debug_struct("DownloadFile")
                .field("filename", filename)
                .field("content_bytes", &content.len())
                .finish(),
            Self::StartQrScanner { generation } => formatter
                .debug_struct("StartQrScanner")
                .field("generation", generation)
                .finish(),
            Self::StopQrScanner => formatter.write_str("StopQrScanner"),
        }
    }
}

// One screen at a time in the model; boxing each screen would ripple through all state
// handling for no runtime benefit.
#[allow(clippy::large_enum_variant, reason = "one screen at a time")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Integration(Box<IntegrationScreen>),
    Booting,
    BootFailed(ApiError),
    Landing,
    SignUp(SignUpForm),
    SignIn(SignInForm),
    VerifyPending(VerifyPending),
    VerifyConfirm(VerifyConfirm),
    Forgot(ForgotForm),
    Reset(ResetForm),
    SignedOut,
    Dashboard(DashboardScreen),
    AddCredit(CreditForm),
    CreditReturn(CreditReturn),
    Funding(FundingScreen),
    Statements(StatementsScreen),
    PlaySessions(PlaySessionsScreen),
    Assets(AssetsScreen),
    Settings(SettingsScreen),
    Campaign(CampaignScreen),
    Lobby(LobbyScreen),
    Play(PlayScreen),
    /// The Play now tab of the game launcher, until the press is answered.
    LauncherNew(LauncherNewScreen),
    Join(JoinScreen),
    Admin(AdminScreen),
    /// Signed in, but the server does not grant this account the operator console.
    NotPermitted,
    /// A staff member whose sign-in has not passed its second step yet.
    SecondStep(SecondStepForm),
    /// Setting up a staff member's authenticator from the emailed link.
    StaffEnrol(StaffEnrolScreen),
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum History {
    Push,
    /// This page's address is replaced: Back skips it (the launcher's Play now tab).
    Replace,
    /// The browser already moved (back or forward).
    Keep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub route: Route,
    pub session: Remote<SessionView>,
    pub screen: Screen,
    pub generation: u64,
    pub offset_east_minutes: i32,
    /// The language of the sign-in screens (`?lang=`, kept for the session).
    pub language: crate::copy::Lang,
    /// The browser's clock as of the last message that carried it; views never read a clock.
    pub now_ms: u64,
    /// The page's monotonic clock (milliseconds since the page opened) as of the last message that
    /// carried it: the session page's polling and freshness run on it, so a change of the
    /// device's time never stalls or hurries them.
    pub elapsed_ms: u64,
    pub notice: Option<Notice>,
    after_sign_in: Option<Route>,
    sent_to: Option<String>,
    pub play_now: Submit,
    pub entering_live_play: Submit,
    pub starting_live_session: Submit,
    pub live_session: Option<LiveSessionView>,
    pub play_operation: Remote<String>,
    /// The adventure the last named Play button asked for, kept to offer replacing an open table.
    pub play_adventure: Option<String>,
    /// The open lobby the last Play now asked to close for `play_adventure`, kept after an unknown
    /// result so the host can repeat that destructive confirmation under the same operation key.
    pub play_replace: Option<String>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            route: Route::Landing,
            session: Remote::Loading,
            screen: Screen::Booting,
            generation: 0,
            offset_east_minutes: 0,
            language: crate::copy::Lang::default(),
            now_ms: 0,
            elapsed_ms: 0,
            notice: None,
            after_sign_in: None,
            sent_to: None,
            play_now: Submit::Idle,
            entering_live_play: Submit::Idle,
            starting_live_session: Submit::Idle,
            live_session: None,
            play_operation: Remote::Loading,
            play_adventure: None,
            play_replace: None,
        }
    }
}

impl Model {
    pub fn account(&self) -> Option<&AccountView> {
        self.session
            .ready()
            .and_then(|session| session.account.as_ref())
    }

    /// Whether this deployment launches standalone live sessions directly via
    /// `POST /app/api/live-session` instead of placing tables on separate table hosts.
    pub fn live_session_available(&self) -> bool {
        self.session
            .ready()
            .is_some_and(|session| session.live_session_available)
    }

    /// The CSRF token every mutating request carries; empty until the session has loaded.
    pub fn csrf(&self) -> &str {
        self.session
            .ready()
            .map_or("", |session| session.csrf.as_str())
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Started {
                route,
                offset_east_minutes,
            } => {
                self.offset_east_minutes = offset_east_minutes;
                // `entry::boot` already removed any token from the address bar.
                self.route = route;
                vec![self.api(ApiCall::Session)]
            }
            Msg::LocationChanged(route) => self.navigate(route, History::Keep),
            Msg::Clock { now_ms, elapsed_ms } => {
                self.now_ms = now_ms;
                self.elapsed_ms = elapsed_ms;
                Vec::new()
            }
            Msg::Intent(intent) => self.intent(intent),
            Msg::Edit(field, value) => {
                self.edit(field, value);
                Vec::new()
            }
            Msg::Toggle(field, is_on) => {
                self.toggle(field, is_on);
                Vec::new()
            }
            Msg::Replied { generation, reply } if generation == self.generation => {
                self.reply(reply)
            }
            Msg::OperationIssued {
                generation,
                slot,
                result,
            } if generation == self.generation => {
                self.operation_issued(slot, result.map(|view| view.operation));
                self.launcher_key_issued()
            }
            Msg::TimerFired { generation } if generation == self.generation => self.timer_fired(),
            Msg::ReferenceNotKept => {
                self.credit_reference_not_kept();
                Vec::new()
            }
            Msg::Recalled(pending) => self.credit_recalled(pending),
            Msg::TableActionKept {
                session_id,
                is_kept,
            } => self.table_action_kept(&session_id, is_kept),
            Msg::TableActionRecalled {
                session_id,
                own,
                has_other_account,
            } => self.table_action_recalled(&session_id, own, has_other_account),
            Msg::LanguageChosen(language) => {
                self.language = language;
                vec![
                    Effect::SetLanguage(crate::copy::page_language(&self.screen, language)),
                    Effect::Title(crate::copy::title_in(&self.screen, language)),
                ]
            }
            Msg::LauncherKeyChecked { operation, is_kept } => {
                self.launcher_key_checked(&operation, is_kept)
            }
            Msg::LeaveRefused => self.credit_leave_refused(),
            Msg::FileSaveAttempted { is_started } => self.file_save_attempted(is_started),
            Msg::QrScanOutcome {
                generation,
                outcome,
            } if generation == self.generation => self.qr_scan_outcome(outcome),
            Msg::Replied { .. }
            | Msg::OperationIssued { .. }
            | Msg::TimerFired { .. }
            | Msg::QrScanOutcome { .. } => Vec::new(),
        }
    }

    pub(crate) fn api(&self, call: ApiCall) -> Effect {
        Effect::Api {
            generation: self.generation,
            call,
        }
    }

    pub(crate) fn issue_operation(&self, slot: OperationSlot) -> Effect {
        Effect::IssueOperation {
            generation: self.generation,
            slot,
        }
    }

    fn intent(&mut self, intent: Intent) -> Vec<Effect> {
        match intent {
            Intent::Integration(intent) => self.integration_intent(intent),
            Intent::Go(route) => {
                self.notice = None;
                self.navigate(route, History::Push)
            }
            Intent::PlayNow => self.press_play_now(None, false),
            Intent::PlayAdventure(adventure_id) => self.press_play_now(Some(adventure_id), false),
            Intent::ReplaceTableWith(adventure_id) => self.press_play_now(Some(adventure_id), true),
            Intent::LauncherOpened(operation) => self.launcher_opened(operation),
            Intent::Retry => {
                if let Some(effects) = self.retry_filtered_list() {
                    return effects;
                }
                if matches!(self.screen, Screen::BootFailed(_)) {
                    self.screen = Screen::Booting;
                    self.session = Remote::Loading;
                    return vec![self.api(ApiCall::Session)];
                }
                self.navigate(self.route.clone(), History::Keep)
            }
            Intent::SignOut => {
                self.notice = None;
                vec![self.api(ApiCall::SignOut)]
            }
            Intent::UseDevSignIn(index) => {
                self.use_dev_sign_in(index);
                Vec::new()
            }
            Intent::OpenDevVerifyLink => self.open_dev_verify_link(),
            Intent::EnterLivePlay => self.enter_live_play(),
            Intent::StartLiveSession {
                session_id,
                adventure_id,
            } => self.start_live_session(session_id, adventure_id),
            Intent::CopyText(text) => vec![Effect::CopyText(text)],
            Intent::Submit(form) => self.submit(form),
            Intent::ChooseLanguage(language) => {
                self.language = language;
                vec![
                    Effect::RememberLanguage(language),
                    Effect::SetLanguage(crate::copy::page_language(&self.screen, language)),
                    Effect::Title(crate::copy::title_in(&self.screen, language)),
                ]
            }
            other => match &self.screen {
                Screen::Admin(_) => self.admin_intent(other),
                _ => self.customer_intent(other),
            },
        }
    }

    fn submit(&mut self, form: Form) -> Vec<Effect> {
        let mut effects = match form {
            Form::SignUp | Form::SignIn | Form::VerifyEmail | Form::Forgot | Form::Reset => {
                self.submit_auth(form)
            }
            Form::Credit
            | Form::Pace
            | Form::Allocate
            | Form::Profile
            | Form::ChangeEmail
            | Form::ChangePassword
            | Form::Preferences
            | Form::Export
            | Form::ExportDownload
            | Form::Close => self.submit_customer(form),
            Form::Search
            | Form::Refund
            | Form::Goodwill
            | Form::Action
            | Form::StaffAction
            | Form::SuspensionLookup
            | Form::SuspensionErase
            | Form::Reverse
            | Form::CampaignSettings
            | Form::CodeLookup => self.submit_customer(form),
            Form::LauncherSettings => self.submit_launcher(form),
            Form::StaffConfirm | Form::StaffSecondStep => self.submit_staff(form),
            Form::TableSearch | Form::TableAction => self.submit_admin(form),
        };
        if effects.is_empty() && self.has_refused_form() {
            effects.push(Effect::Focus(FocusTarget::ErrorSummary));
        }
        effects
    }

    fn edit(&mut self, field: Field, value: String) {
        if self.edit_integration(field, &value)
            || self.edit_launcher(field, &value)
            || self.edit_staff(field, &value)
        {
            return;
        }
        if !self.edit_auth(field, &value) && !self.edit_customer(field, &value) {
            self.edit_admin(field, value);
        }
    }

    fn toggle(&mut self, field: Field, is_on: bool) {
        if self.toggle_launcher(field, is_on) {
            return;
        }
        if let (Screen::Integration(screen), Field::Integration(field)) = (&mut self.screen, field)
        {
            if let IntegrationScreen::Share(s) = &mut **screen {
                if s.submit.is_sending() {
                    return;
                }
                match field {
                    IntegrationField::Indexing => s.indexing = is_on,
                    IntegrationField::Embeds => s.embeds = is_on,
                    _ => {}
                }
            }
            return;
        }
        match (&mut self.screen, field) {
            (
                Screen::Admin(screen),
                field @ (Field::StaffActionSendReset
                | Field::StaffActionClearDisplayName
                | Field::StaffActionResetEmailPreferences
                | Field::StaffActionHoldPortraits
                | Field::StaffActionConfirmChild),
            ) => {
                screen.toggle_staff_field(field, is_on);
            }
            (Screen::SignUp(form), Field::IsAdult) => form.is_adult = is_on,
            (Screen::SignUp(form), Field::AcceptsTerms) => form.accepts_terms = is_on,
            (Screen::Settings(screen), Field::CloseUnderstood) => screen.close_understood = is_on,
            (Screen::Settings(screen), Field::ProductNews) => screen.product_news = is_on,
            (Screen::Settings(screen), Field::SessionReminders) => {
                screen.session_reminders = is_on;
            }
            (Screen::Funding(screen), Field::AllocateConsent) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    edit.consents_to_host_spending = is_on;
                }
            }
            _ => self.toggle_campaign(field, is_on),
        }
    }

    fn operation_issued(&mut self, slot: OperationSlot, result: Result<String, ApiError>) {
        let operation = Remote::from_result(result);
        match (&mut self.screen, slot) {
            (Screen::SignUp(form), _) => form.operation = operation,
            // A resumed attempt keeps its remembered operation id; a fresh one would start a
            // second checkout.
            (Screen::AddCredit(form), _) if form.locked_cents.is_some() => {}
            (Screen::AddCredit(form), _) => form.operation = operation,
            (
                Screen::Dashboard(_) | Screen::PlaySessions(_) | Screen::LauncherNew(_),
                OperationSlot::Primary,
            ) => self.play_operation = operation,
            (Screen::Dashboard(screen), OperationSlot::Secondary) => {
                screen.join_operation = operation
            }
            (Screen::Campaign(screen), _) => screen.operation = operation,
            (Screen::Lobby(screen), _) => screen.operation = operation,
            (Screen::Play(screen), _) => screen.operation = operation,
            (Screen::Join(screen), _) => screen.operation = operation,
            (Screen::Funding(screen), OperationSlot::Primary) => {
                if let Some(edit) = screen.edit.as_mut() {
                    edit.operation = operation;
                }
            }
            (Screen::Funding(screen), OperationSlot::Secondary) => {
                if let Some(edit) = screen.allocation.as_mut() {
                    edit.operation = operation;
                }
            }
            (Screen::Settings(screen), OperationSlot::Primary) => {
                screen.profile_operation = operation.clone();
                screen.email_operation = operation.clone();
                screen.preferences_operation = operation;
            }
            (Screen::Settings(screen), OperationSlot::Export) => {
                screen.export_operation = operation;
            }
            (Screen::Settings(screen), OperationSlot::Secondary) => {
                screen.close_operation = operation;
            }
            (Screen::Admin(screen), slot) => screen.operation_issued(slot, operation),
            _ => {}
        }
    }

    fn reply(&mut self, reply: Reply) -> Vec<Effect> {
        if let Some(error) = reply_error(&reply)
            && error.code == ErrorCode::SignedOut
            && !matches!(reply, Reply::Session(_) | Reply::SignedIn(_))
        {
            return self.session_ended();
        }
        match reply {
            Reply::Integration(answer) => self.integration_reply(answer),
            Reply::Session(result) => self.session_loaded(result),
            Reply::SignedOut(result) => self.signed_out(result),
            reply @ (Reply::SignedUp(_)
            | Reply::SignedIn(_)
            | Reply::Verified(_)
            | Reply::DevVerifyLink(_)
            | Reply::Resent(_)
            | Reply::ForgotSent(_)
            | Reply::Reset(_)) => self.auth_reply(reply),
            Reply::TableToken(result) => self.live_play_token(result),
            Reply::LiveSession(result) => self.live_session_started(result),
            reply @ (Reply::StaffEnrolment(_) | Reply::StaffAccepted(_) | Reply::StaffList(_)) => {
                self.staff_reply(reply)
            }
            reply @ (Reply::AdminSummary(_)
            | Reply::AdminAccounts(_)
            | Reply::AdminAccount(_)
            | Reply::AdminAction(_)
            | Reply::SuspensionRecord(_)
            | Reply::Disputes(_)
            | Reply::Reconciliation(_)
            | Reply::Providers(_)
            | Reply::ReviewQueue(_)
            | Reply::Audit(_)
            | Reply::AdminTables(_)
            | Reply::AdminTable(_)) => self.admin_reply(reply),
            reply => self.customer_reply(reply),
        }
    }

    fn session_loaded(&mut self, result: Result<SessionView, ApiError>) -> Vec<Effect> {
        match result {
            Ok(session) => {
                self.session = Remote::Ready(session);
                if self.screen == Screen::Booting {
                    return self.navigate(self.route.clone(), History::Keep);
                }
                if matches!(
                    &self.screen,
                    Screen::VerifyConfirm(screen)
                        if screen.outcome == Some(crate::wire::VerifyOutcome::Verified)
                ) && self.account().is_some()
                {
                    self.notice = Some(Notice::EmailVerified);
                    return self.navigate(Route::Dashboard, History::Push);
                }
                // A refresh after a change (verification, profile): the screen stays.
                Vec::new()
            }
            Err(_error) if self.screen != Screen::Booting => Vec::new(),
            Err(error) => {
                self.session = Remote::Failed(error);
                self.screen = Screen::BootFailed(error);
                vec![Effect::Focus(FocusTarget::Heading)]
            }
        }
    }

    fn signed_out(&mut self, result: Result<SessionView, ApiError>) -> Vec<Effect> {
        match result {
            Ok(session) => {
                self.session = Remote::Ready(session);
                self.after_sign_in = None;
                self.live_session = None;
                self.starting_live_session = Submit::Idle;
                self.navigate(Route::SignedOut, History::Push)
            }
            Err(error) if error.code == ErrorCode::SignedOut => self.session_ended(),
            // The cookie may still be valid: stay put and say so, so the person tries again.
            Err(_) => {
                self.notice = Some(Notice::SignOutFailed);
                vec![Effect::Focus(FocusTarget::Notice)]
            }
        }
    }

    /// The server no longer accepts the session: reload it, then ask the person to sign in.
    fn session_ended(&mut self) -> Vec<Effect> {
        self.generation += 1;
        if self.route.audience() != Audience::Anyone {
            self.after_sign_in = Some(self.route.clone());
        }
        self.notice = Some(Notice::SessionEnded);
        self.live_session = None;
        self.starting_live_session = Submit::Idle;
        self.route = Route::SignIn;
        self.session = Remote::Loading;
        self.screen = Screen::Booting;
        vec![
            Effect::CancelPending,
            Effect::ReplaceUrl(Route::SignIn.path()),
            self.api(ApiCall::Session),
        ]
    }

    fn navigate(&mut self, requested: Route, history: History) -> Vec<Effect> {
        if self.session.ready().is_none() {
            self.route = requested;
            return Vec::new();
        }
        self.generation += 1;
        self.entering_live_play = Submit::Idle;
        self.starting_live_session = Submit::Idle;
        let route = self.guard(requested.clone());
        let mut effects = vec![Effect::CancelPending];
        match history {
            History::Push => effects.push(Effect::PushUrl(route.path())),
            History::Replace => effects.push(Effect::ReplaceUrl(route.path())),
            History::Keep if route != requested || requested.carries_token() => {
                effects.push(Effect::ReplaceUrl(route.path()));
            }
            History::Keep => {}
        }
        self.route = route;
        effects.extend(self.enter());
        effects.push(Effect::Title(crate::copy::title_in(
            &self.screen,
            self.language,
        )));
        effects.push(Effect::SetLanguage(crate::copy::page_language(
            &self.screen,
            self.language,
        )));
        effects.push(Effect::Focus(FocusTarget::Heading));
        effects
    }

    /// Picks the screen a person may see here; access itself is the server's decision.
    fn guard(&mut self, route: Route) -> Route {
        let account = self.account();
        match (route.audience(), account) {
            (Audience::SignedOut, Some(_)) => Route::Dashboard,
            (Audience::Anyone, Some(_)) if route == Route::Landing => Route::Dashboard,
            (Audience::Customer | Audience::Operator, None) => {
                self.after_sign_in = Some(route);
                if self.notice.is_none() {
                    self.notice = Some(Notice::SignInToContinue);
                }
                Route::SignIn
            }
            _ => route,
        }
    }

    /// Builds the current route's screen and asks for what it needs.
    fn enter(&mut self) -> Vec<Effect> {
        let route = self.route.clone();
        match route {
            Route::DeveloperTokens | Route::Share { .. } => self.enter_integration(route),
            Route::GoogleWelcome => {
                self.notice = Some(Notice::EmailVerified);
                self.route = Route::Dashboard;
                self.enter_customer(Route::Dashboard)
            }
            Route::Landing => {
                self.screen = Screen::Landing;
                Vec::new()
            }
            Route::SignedOut => {
                self.screen = Screen::SignedOut;
                Vec::new()
            }
            Route::NotFound => {
                self.screen = Screen::NotFound;
                Vec::new()
            }
            Route::SignUp
            | Route::SignIn
            | Route::VerifyEmail { .. }
            | Route::ForgotPassword
            | Route::ResetPassword { .. } => self.enter_auth(route),
            Route::Admin(admin) => {
                let Some(operator) = self.account().and_then(|account| account.operator.as_ref())
                else {
                    self.screen = Screen::NotPermitted;
                    return Vec::new();
                };
                if !operator.has_second_factor {
                    self.enter_second_step(admin);
                    return Vec::new();
                }
                self.enter_admin(admin)
            }
            Route::StaffEnrol { token } => self.enter_staff_enrol(token),
            Route::Dashboard
            | Route::AddCredit
            | Route::CreditReturn { .. }
            | Route::Funding
            | Route::Statements
            | Route::PlaySessions
            | Route::Assets
            | Route::Settings
            | Route::Campaign { .. }
            | Route::Lobby { .. }
            | Route::Play { .. }
            | Route::LauncherNew(_)
            | Route::Join { .. } => self.enter_customer(route),
        }
    }

    /// Consumes the one-time notice when a screen shows it.
    pub fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }

    fn has_refused_form(&self) -> bool {
        crate::copy::refused_form_error(self).is_some()
    }
}

fn reply_error(reply: &Reply) -> Option<ApiError> {
    fn of<T>(result: &Result<T, ApiError>) -> Option<ApiError> {
        result.as_ref().err().copied()
    }
    match reply {
        Reply::Integration(answer) => answer.error(),
        Reply::Session(result) | Reply::SignedIn(result) | Reply::SignedOut(result) => of(result),
        Reply::Operation(result) => of(result),
        Reply::SignedUp(result)
        | Reply::Resent(result)
        | Reply::ForgotSent(result)
        | Reply::ProfileSaved(result) => of(result),
        Reply::Verified(result) => of(result),
        Reply::DevVerifyLink(result) => of(result),
        Reply::Reset(result) => of(result),
        Reply::TableToken(result) => of(result),
        Reply::LiveSession(result) => of(result),
        Reply::Overview(result) => of(result),
        Reply::CreditOffers(result) => of(result),
        Reply::CheckoutCreated(result) => of(result),
        Reply::Checkout(result) => of(result),
        Reply::Funding(result) | Reply::PaceSaved(result) | Reply::Allocated(result) => of(result),
        Reply::Statements { result, .. } => of(result),
        Reply::AccountStats(result) => of(result),
        Reply::PlaySessions { result, .. } => of(result),
        Reply::Assets { result, .. } => of(result),
        Reply::EmailChangeSent(result) => of(result),
        Reply::PasswordChanged(result) => of(result),
        Reply::PreferencesSaved(result) => of(result),
        Reply::ExportRequested(result) => of(result),
        Reply::ExportDownloaded(result) => of(result),
        Reply::Settings(result) => of(result),
        Reply::Revoked(result) => of(result),
        Reply::Closed(result) => of(result),
        Reply::AdminSummary(result) => of(result),
        Reply::AdminAccounts(result) => of(result),
        Reply::AdminAccount(result) => of(result),
        Reply::AdminAction(result) => of(result),
        Reply::SuspensionRecord(result) => of(result),
        Reply::Disputes(result) => of(result),
        Reply::Reconciliation(result) => of(result),
        Reply::Providers(result) => of(result),
        Reply::ReviewQueue(result) => of(result),
        Reply::Audit(result) => of(result),
        Reply::Dashboard(result) => of(result),
        Reply::PlayNow(result) => of(result),
        Reply::CampaignSettings(result) => of(result),
        Reply::LauncherSettings(result) => of(result),
        Reply::StaffEnrolment(result) => of(result),
        Reply::StaffAccepted(result) => of(result),
        Reply::StaffList(result) => of(result),
        Reply::Campaign(result) => of(result),
        Reply::JoinPending(result) => of(result),
        Reply::InvitationCreated(result) => of(result),
        Reply::Left(result) | Reply::JoinHeld(result) => of(result),
        Reply::LobbyOpened(result) => of(result),
        Reply::Lobby(result) => of(result),
        Reply::GameLaunch(result) | Reply::Table(result) => of(result),
        Reply::TableSeen(result) => of(result),
        Reply::LobbyCancelled(result) => of(result),
        Reply::JoinPreview(result) => of(result),
        Reply::Joined(result) => of(result),
        Reply::CodeRequested(result) => of(result),
        Reply::AdminTables(result) => of(result),
        Reply::AdminTable(result) => of(result),
    }
}

#[cfg(test)]
mod state_tests;

#[cfg(test)]
mod debug_redaction_tests {
    use super::{Effect, Intent};

    #[test]
    fn copy_text_intent_and_effect_redact_payload_in_debug() {
        let secret = "JBSWY3DPEHPK3PXP-SUPER-SECRET-TOTP";
        let intent = Intent::CopyText(secret.to_owned());
        let effect = Effect::CopyText(secret.to_owned());
        let intent_dbg = format!("{intent:?}");
        let effect_dbg = format!("{effect:?}");
        assert!(!intent_dbg.contains(secret), "leaked secret: {intent_dbg}");
        assert!(!effect_dbg.contains(secret), "leaked secret: {effect_dbg}");
        assert!(intent_dbg.contains("[redacted]"), "got: {intent_dbg}");
        assert!(effect_dbg.contains("[redacted]"), "got: {effect_dbg}");
    }
}
