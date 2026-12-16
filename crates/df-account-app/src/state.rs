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
mod effect;
mod field;
mod integration_flow;
mod intent;
mod launcher_flow;
mod staff_flow;
mod table_flow;
mod update;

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
pub use effect::{Effect, FocusTarget, Msg, OperationSlot, PendingCheckout};
pub use field::Field;
pub use integration_flow::{
    IntegrationField, IntegrationIntent, IntegrationScreen, SharingScreen, TokensScreen,
};
pub use intent::{Form, Intent};
pub use launcher_flow::{LIVE_FIELDS, LauncherForm, LauncherNewScreen};
pub use staff_flow::{SecondStepForm, StaffEnrolScreen};
pub use table_flow::{
    ACTION_CLIENT_TIMEOUT_MS, ACTION_DEADLINE_MS, GIVE_UP_MS, PendingTableAction, PlayScreen,
    READ_CLIENT_TIMEOUT_MS, READ_DEADLINE_MS, ReplayBlock, SLOW_START_POLLS, STALE_LINK_MS,
    STOP_VISIBLE_BOUND_MS, STOP_VISIBLE_WITH_ACTION_BOUND_MS, TableSync,
};

#[cfg(test)]
use field::FIELDS;

use crate::{
    api::{ApiCall, Reply},
    route::Route,
    wire::{AccountView, ApiError, ErrorCode, LiveSessionView, SessionView},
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

    /// Consumes the one-time notice when a screen shows it.
    pub fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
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
