//! User intents and form identifiers for the account app state machine.

use super::{ActionTarget, IntegrationIntent, RequestDecision, StaffActionKind};
use crate::route::Route;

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
