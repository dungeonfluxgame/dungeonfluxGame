//! State-machine input messages (`Msg`) and output side effects (`Effect`).

use super::{Field, Intent, PendingTableAction};
use crate::{
    api::{ApiCall, Reply},
    route::Route,
    wire::{ApiError, OperationView},
};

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
