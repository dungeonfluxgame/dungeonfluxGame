//! Every sentence the app shows about an outcome: what happened and what to do next (plan 11; the
//! UX clarity bar). One table per closed set, so a new error code or refusal cannot ship silent.

mod auth_locale;
pub mod campaign;
pub mod credit;
pub mod dashboard;
pub mod history;
pub mod join;
pub mod launcher;
pub mod settings;
pub mod shell;
pub use auth_locale::{AuthText, auth, sent_to};

/// One line of copy in `[English, Spanish, German, French]` (`Lang` order); English is the
/// source (`planning/i18n-account-app.md`). Made with `Tr::new` in a `const`, so a missing or
/// empty translation is a build error, never a runtime fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tr([&'static str; 4]);

impl Tr {
    /// Refuses (at compile time, in a `const`) a line with an empty translation.
    pub const fn new(lines: [&'static str; 4]) -> Self {
        let mut index = 0;
        while index < lines.len() {
            assert!(!lines[index].is_empty(), "a translation is empty");
            index += 1;
        }
        Self(lines)
    }

    /// The line in `lang`.
    pub const fn get(self, lang: Lang) -> &'static str {
        self.0[lang.index()]
    }
}

/// The language of the sign-in screens: the public site's, chosen by `?lang=` on the address and
/// kept for the browser session. English is the source and the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    /// English: the source language and the default.
    #[default]
    En,
    /// Spanish.
    Es,
    /// German.
    De,
    /// French.
    Fr,
}

impl Lang {
    /// Every language the app speaks, in table order.
    pub const ALL: [Self; 4] = [Self::En, Self::Es, Self::De, Self::Fr];

    /// The language's name in itself, for the language picker.
    pub const fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Es => "Español",
            Self::De => "Deutsch",
            Self::Fr => "Français",
        }
    }

    /// Position in a `[English, Spanish, German, French]` table.
    pub const fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::Es => 1,
            Self::De => 2,
            Self::Fr => 3,
        }
    }

    /// The code written on the address and in `<html lang>`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
            Self::De => "de",
            Self::Fr => "fr",
        }
    }

    /// `es`, `de`, `fr` or `en` (any case, and a region such as `es-MX` counts as its language).
    pub fn from_code(code: &str) -> Option<Self> {
        let language = code.trim().split(['-', '_']).next()?.to_ascii_lowercase();
        [Self::En, Self::Es, Self::De, Self::Fr]
            .into_iter()
            .find(|lang| lang.code() == language)
    }

    /// The language a query string (`a=1&lang=es`, without the `?`) asks for, if it asks for one
    /// the app has.
    pub fn from_query(query: &str) -> Option<Self> {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == "lang")
            .and_then(|(_, value)| Self::from_code(value))
    }
}

use crate::{
    state::{AdminScreen, Field, Model, Screen},
    wire::{
        ApiError, AuditAction, DeviceKind, DisputeStatus, ErrorCode, LedgerKind, LineStatus,
        OperatorCapability, PacePreset, ProviderHealth, ReconciliationKind, Refusal, ReviewFlag,
        StatementCategory,
    },
    wire_campaign::Reason,
};

/// Whether a screen is translated (`planning/i18n-account-app.md`): every screen a customer
/// sees, from sign-in to the game launcher. The landing page belongs to the public site, and the
/// developer tokens, staff and operator screens are English for now; they say so with
/// `<html lang="en">`.
pub const fn is_localized(screen: &Screen) -> bool {
    !matches!(
        screen,
        Screen::Landing
            | Screen::Integration(_)
            | Screen::Admin(_)
            | Screen::SecondStep(_)
            | Screen::StaffEnrol(_)
    )
}

/// The language the page is in right now: the chosen one on a translated screen, English on
/// every other, so `<html lang>` always tells the truth.
pub fn page_language(screen: &Screen, chosen: Lang) -> Lang {
    if is_localized(screen) {
        chosen
    } else {
        Lang::En
    }
}

/// What happened, and what the person can do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem {
    pub what: &'static str,
    pub fix: &'static str,
}

pub fn problem(error: ApiError) -> Problem {
    if let Some(reason) = error.reason {
        return reason_problem(reason);
    }
    if let Some(refusal) = error.refusal {
        return Problem {
            what: refusal_message(refusal),
            fix: "",
        };
    }
    let (what, fix) = match error.code {
        ErrorCode::SignedOut => (
            "You are signed out.",
            "Sign in again to continue; nothing you saved is lost.",
        ),
        ErrorCode::Forbidden => (
            "Your account cannot do this.",
            "If you think it should, contact support with what you were trying to do.",
        ),
        ErrorCode::NotVerified => (
            "Your email address is not verified yet.",
            "Open the link we emailed you, or send a new one from your dashboard.",
        ),
        ErrorCode::CsrfRefused => (
            "For your safety, this request was not accepted.",
            "Reload the page and try again.",
        ),
        ErrorCode::Throttled => (
            "Too many attempts in a short time.",
            "Wait a while, then try again.",
        ),
        ErrorCode::NotFound => (
            "We could not find that.",
            "Check the link, or go back to your dashboard.",
        ),
        ErrorCode::Invalid => (
            "Something in the form needs changing.",
            "Check each field and send it again.",
        ),
        ErrorCode::StaleForm => (
            "This form was open too long.",
            "Send it again; we have refreshed it for you.",
        ),
        ErrorCode::Unavailable => (
            "We could not reach DungeonFlux just now. Nothing was changed.",
            "Check your connection and try again in a moment.",
        ),
        ErrorCode::Busy => (
            "DungeonFlux is busy right now. Nothing was changed.",
            "Try again in a few seconds.",
        ),
        ErrorCode::UnknownOutcome => (
            "We could not confirm whether that went through.",
            concat!(
                "Reload this page to see the current state before trying again, so nothing ",
                "happens twice. A payment you were starting is kept and resumes under the same ",
                "reference."
            ),
        ),
    };
    Problem { what, fix }
}

pub fn refusal_message(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::EmailEmpty => "Enter your email address.",
        Refusal::EmailTooLong => {
            "That email address is too long. Use one of 254 characters or fewer."
        }
        Refusal::EmailMalformed => "Enter an email address like name@example.com.",
        Refusal::PasswordTooShort => "Use a password of at least 12 characters.",
        Refusal::PasswordTooLong => "Use a password of at most 128 characters.",
        Refusal::PasswordMatchesEmail => "Choose a password that is not your email address.",
        Refusal::PasswordCommon => {
            "That password is too common and easy to guess. Choose another one."
        }
        Refusal::PasswordMismatch => {
            "The two passwords are different. Type the same password twice."
        }
        Refusal::WrongPassword => {
            "That email and password do not match an account. Check both and try again."
        }
        Refusal::ReauthenticationRequired => {
            "Confirm it is you with Google in Sign-in methods, then try again within five minutes."
        }
        Refusal::AdultRequired => concat!(
            "DungeonFlux is for United States adults. ",
            "Confirm that you are 18 or older and a United States resident."
        ),
        Refusal::UsResidentRequired => concat!(
            "DungeonFlux is currently limited to United States residents (18+). ",
            "Confirm that you are a United States resident."
        ),
        Refusal::TermsRequired => "Accept the terms and privacy notice to create an account.",
        Refusal::DisplayNameTooLong => "Use a display name of 40 characters or fewer.",
        Refusal::DisplayNameControlCharacter => {
            "Use letters, numbers and spaces in your display name."
        }
        Refusal::AmountOutOfRange => "Choose an amount, or enter one within the range shown.",
        Refusal::InsufficientCredit => {
            concat!(
                "You do not have enough credit for this table's spending limit. ",
                "Add credit, then press Play now again."
            )
        }
        Refusal::MethodNotChosen => "Choose how you want to pay.",
        Refusal::CheckoutEnded => {
            concat!(
                "That payment page is no longer open. Nothing was charged; ",
                "choose an amount to start again."
            )
        }
        Refusal::ReasonRequired => "Give a reason; it is kept in the audit log.",
        Refusal::ReasonTooLong => "Keep the reason under 500 characters.",
        Refusal::SupportCaseRequired => "Enter the support case this credit belongs to.",
        Refusal::CeilingOutOfRange => "Enter an hourly maximum within the range shown.",
        Refusal::ConfirmationRequired => {
            "Tick the box to confirm you understand what closing does."
        }
        Refusal::ConsentRequired => "Tick the box to agree before you add credit to this table.",
        Refusal::CampaignNameRequired
        | Refusal::CampaignNameTooLong
        | Refusal::AdventureRequired
        | Refusal::ContentRatingRequired
        | Refusal::SeatsOutOfRange => "This request is no longer available.",
        Refusal::CodeRequired => "Enter the code shown on the screen.",
        Refusal::PriceChanged => "The price changed. Check the price shown and try again.",
        Refusal::TableAlreadyOpen => {
            "You already have a table open. Resume it, or close it and start this adventure."
        }
        Refusal::TableRunning => "Your game is running. Resume it before starting another.",
        Refusal::TableWithdrawn => {
            "That table was not opened because another opened first. Press Play now again."
        }
        Refusal::AdventureUnavailable => "That adventure is not available.",
        Refusal::SafetyEntriesOutOfRange => {
            "Keep to 20 lines and 20 veils, one per row, each at most 120 characters."
        }
        Refusal::HumourOutOfRange => "Choose how much humour the story has.",
        Refusal::StaffCodeRefused => {
            "That code did not work. Enter the 6-digit code your authenticator app shows now."
        }
        Refusal::StaffSignInAgain => {
            "Sign in again, then open the link in your email again. It works for 15 minutes."
        }
        Refusal::StaffThrottled => "Too many wrong codes. Wait 15 minutes, then try again.",
        Refusal::StaffLocked => {
            "Too many wrong codes. Ask the account owner to reset your authenticator."
        }
        Refusal::StaffLinkInvalid => {
            "This set-up link has been used, has expired or was replaced. Ask for a new one."
        }
        Refusal::StaffRolesUnavailable => {
            "The staff roles file is unavailable, so staff features are off. Ask the site owner."
        }
        Refusal::AccountSuspended => "This account is suspended. Contact support.",
        Refusal::StaffActionOnSelf => "Staff actions cannot be used on your own account.",
        Refusal::StaffActionOnStaff => {
            "This is a staff account. Staff access is changed only on the server."
        }
        Refusal::StaffHourlyLimit => {
            "You have reached 10 suspensions, sign-outs and deletions this hour. Try again later."
        }
        Refusal::SuspensionChanged => {
            "The suspension has changed since you opened this page. Reload it and check again."
        }
        Refusal::AlreadyVerifiedAddress => "This address is already verified. Nothing was sent.",
        Refusal::StaffActionRefusedBefore => {
            "This request was refused before and nothing changed. Reload the page and start again."
        }
        Refusal::ProfileResetNothingChosen => "Choose at least one part of the profile to reset.",
        Refusal::ClosureBlocked => {
            "Something is still outstanding on this account (listed on the page). Settle it first."
        }
        Refusal::AccountNotClosing => {
            "This account is not closing, or its restore window has ended. Nothing changed."
        }
        Refusal::StaffUnsuspendFirst => "This account is suspended. End the suspension first.",
        Refusal::RequestDateInvalid => {
            "Enter the date of the request: a real date, not in the future."
        }
        Refusal::ChildDeletionNotConfirmed => {
            "Confirm that this account belongs to a child and must be deleted now."
        }
        Refusal::NoSignupFlag => "This account has no sign-up flag to review. Nothing changed.",
        Refusal::NotReversible => "This action cannot be reversed. Nothing changed.",
        Refusal::ReverseSuperseded => {
            "The account has changed since this action, or it was reversed already. Nothing \
             changed."
        }
    }
}

/// The field a refusal is about, so the error summary can link to it.
pub fn refusal_field(refusal: Refusal) -> Option<Field> {
    Some(match refusal {
        Refusal::EmailEmpty | Refusal::EmailTooLong | Refusal::EmailMalformed => Field::Email,
        Refusal::PasswordTooShort
        | Refusal::PasswordTooLong
        | Refusal::PasswordMatchesEmail
        | Refusal::PasswordCommon
        | Refusal::WrongPassword => Field::Password,
        Refusal::PasswordMismatch => Field::Confirmation,
        Refusal::AdultRequired | Refusal::UsResidentRequired => Field::IsAdult,
        Refusal::TermsRequired => Field::AcceptsTerms,
        Refusal::DisplayNameTooLong | Refusal::DisplayNameControlCharacter => Field::DisplayName,
        Refusal::CeilingOutOfRange => Field::CustomCeiling,
        Refusal::SafetyEntriesOutOfRange => Field::Lines,
        Refusal::HumourOutOfRange => Field::Humour,
        Refusal::StaffCodeRefused => Field::StaffCode,
        Refusal::ConfirmationRequired => Field::CloseUnderstood,
        Refusal::ConsentRequired => Field::AllocateConsent,
        Refusal::AmountOutOfRange
        | Refusal::InsufficientCredit
        | Refusal::MethodNotChosen
        | Refusal::CheckoutEnded
        | Refusal::ReauthenticationRequired
        | Refusal::ReasonRequired
        | Refusal::ReasonTooLong
        | Refusal::SupportCaseRequired
        | Refusal::CampaignNameRequired
        | Refusal::CampaignNameTooLong
        | Refusal::AdventureRequired
        | Refusal::ContentRatingRequired
        | Refusal::SeatsOutOfRange
        | Refusal::PriceChanged
        | Refusal::TableAlreadyOpen
        | Refusal::TableRunning
        | Refusal::TableWithdrawn
        | Refusal::AdventureUnavailable
        | Refusal::CodeRequired
        | Refusal::StaffSignInAgain
        | Refusal::StaffThrottled
        | Refusal::StaffLocked
        | Refusal::StaffLinkInvalid
        | Refusal::StaffRolesUnavailable
        | Refusal::AccountSuspended
        | Refusal::StaffActionOnSelf
        | Refusal::StaffActionOnStaff
        | Refusal::StaffHourlyLimit
        | Refusal::SuspensionChanged
        | Refusal::AlreadyVerifiedAddress
        | Refusal::StaffActionRefusedBefore
        | Refusal::ProfileResetNothingChosen
        | Refusal::ClosureBlocked
        | Refusal::AccountNotClosing
        | Refusal::StaffUnsuspendFirst
        | Refusal::RequestDateInvalid
        | Refusal::ChildDeletionNotConfirmed
        | Refusal::NoSignupFlag
        | Refusal::NotReversible
        | Refusal::ReverseSuperseded => return None,
    })
}

/// The refusal of the current screen's form, if one was refused.
pub fn refused_form_error(model: &Model) -> Option<ApiError> {
    match &model.screen {
        Screen::SignUp(form) => form.submit.error(),
        Screen::SignIn(form) => form.submit.error(),
        Screen::VerifyConfirm(screen) => screen.submit.error(),
        Screen::VerifyPending(screen) => screen.resend.error(),
        Screen::Forgot(form) => form.submit.error(),
        Screen::Reset(form) => form.submit.error(),
        Screen::Dashboard(screen) => screen.resend.error().or(screen.join.error()),
        Screen::AddCredit(form) => form.submit.error(),
        Screen::Funding(screen) => screen
            .edit
            .as_ref()
            .and_then(|edit| edit.submit.error())
            .or(screen
                .allocation
                .as_ref()
                .and_then(|edit| edit.submit.error())),
        Screen::Settings(screen) => screen
            .profile
            .error()
            .or(screen.email_change.error())
            .or(screen.password_change.error())
            .or(screen.preferences.error())
            .or(screen.export.error())
            .or(screen.revoke.error())
            .or(screen.close.error()),
        Screen::PlaySessions(_) | Screen::Assets(_) => None,
        Screen::Campaign(screen) => screen.action.error(),
        Screen::Lobby(screen) => screen.action.error(),
        Screen::Play(screen) => screen.launcher.as_ref().and_then(|form| form.save.error()),
        Screen::SecondStep(form) => form.submit.error(),
        Screen::StaffEnrol(screen) => screen.submit.error(),
        Screen::LauncherNew(_) => None,
        Screen::Join(screen) => screen.submit.error(),
        Screen::Admin(AdminScreen::Account(screen)) => screen
            .refund
            .submit
            .error()
            .or(screen.credit.submit.error()),
        Screen::Admin(AdminScreen::Disputes(screen)) => screen
            .action
            .as_ref()
            .and_then(|action| action.submit.error()),
        Screen::Admin(AdminScreen::Providers(screen)) => screen
            .action
            .as_ref()
            .and_then(|action| action.submit.error()),
        Screen::Admin(AdminScreen::Review(screen)) => screen
            .action
            .as_ref()
            .and_then(|action| action.submit.error()),
        _ => None,
    }
}

/// The browser tab title for a screen.
pub fn title(screen: &Screen) -> String {
    title_in(screen, Lang::En)
}

/// The browser tab title in the language of the page.
pub fn title_in(screen: &Screen, lang: Lang) -> String {
    // A screen not translated yet keeps its English title, like its page.
    let lang = page_language(screen, lang);
    let name = match screen {
        Screen::SignUp(_) => auth(lang, AuthText::SignUpTitle),
        Screen::SignIn(_) => auth(lang, AuthText::SignIn),
        Screen::VerifyPending(_) => auth(lang, AuthText::CheckEmail),
        Screen::VerifyConfirm(_) => auth(lang, AuthText::VerifyTitle),
        Screen::Forgot(_) => auth(lang, AuthText::ResetTitle),
        Screen::Reset(_) => auth(lang, AuthText::ChoosePasswordTitle),
        Screen::SignedOut => auth(lang, AuthText::SignedOutTitle),
        Screen::Booting => shell::LOADING.get(lang),
        Screen::BootFailed(_) => shell::CANNOT_REACH.get(lang),
        Screen::Dashboard(_) => shell::YOUR_TABLES.get(lang),
        Screen::AddCredit(_) => shell::ADD_CREDIT.get(lang),
        Screen::CreditReturn(_) => shell::PAYMENT_STATUS.get(lang),
        Screen::Funding(_) => shell::SPENDING_LIMITS.get(lang),
        Screen::Statements(_) => shell::CREDIT.get(lang),
        Screen::PlaySessions(_) => shell::PLAY_HISTORY.get(lang),
        Screen::Assets(_) => shell::ASSETS.get(lang),
        Screen::Settings(_) => shell::ACCOUNT.get(lang),
        Screen::Campaign(_) => shell::CAMPAIGN.get(lang),
        Screen::Lobby(_) => shell::LOBBY.get(lang),
        Screen::Play(_) | Screen::LauncherNew(_) => shell::GAME_LAUNCHER.get(lang),
        Screen::Join(_) => shell::JOIN_TABLE.get(lang),
        Screen::NotPermitted => shell::NOT_AVAILABLE.get(lang),
        Screen::NotFound => shell::PAGE_NOT_FOUND.get(lang),
        // English for now: the landing page is the public site's, the rest are internal.
        Screen::Integration(_) => "Integrations",
        Screen::Landing => "Get $10 of free play",
        Screen::Admin(_) => "Operator console",
        Screen::SecondStep(_) => "Staff sign-in",
        Screen::StaffEnrol(_) => "Set up two-step sign-in",
    };
    format!("{name} | DungeonFlux")
}

/// The form value of a preset (radio inputs carry it).
pub const fn preset_value(preset: PacePreset) -> &'static str {
    match preset {
        PacePreset::Story => "story",
        PacePreset::Immersive => "immersive",
        PacePreset::Cinematic => "cinematic",
        PacePreset::Custom => "custom",
    }
}

pub const fn preset_name(preset: PacePreset) -> &'static str {
    match preset {
        PacePreset::Story => "Story",
        PacePreset::Immersive => "Immersive",
        PacePreset::Cinematic => "Cinematic",
        PacePreset::Custom => "Custom",
    }
}

pub const fn reason_problem(reason: Reason) -> Problem {
    let (what, fix) = match reason {
        Reason::Expired => (
            "This invitation has expired.",
            "Ask whoever sent it for a new one.",
        ),
        Reason::Revoked => (
            "This invitation was withdrawn by the host.",
            "Ask the host for a new invitation.",
        ),
        Reason::Exhausted => (
            "This invitation has been used as many times as it allows.",
            "Ask the host for a new invitation.",
        ),
        Reason::Full => (
            "All seats are taken.",
            concat!(
                "Ask the host to free a seat, or to send you a contributor invitation, ",
                "which needs no seat."
            ),
        ),
        Reason::ContributorsFull => (
            "This table has as many contributors as it allows.",
            "Ask the host whether a seat can open for you instead.",
        ),
        Reason::AlreadyJoined => (
            "You are already a member of this table.",
            "Find it on your dashboard.",
        ),
        Reason::NoLongerValid => (
            "This invitation or code is not valid.",
            "Check that you copied all of it, or ask the host for a new one.",
        ),
        Reason::NotTakingRequests => (
            "This table is not taking join requests right now.",
            "Ask the host for an invitation link instead.",
        ),
        Reason::RequestsFull => (
            "This table has as many waiting requests as it allows.",
            "Try again later, or ask the host for an invitation link.",
        ),
        Reason::AllowBackFirst => (
            "This person was removed from the table.",
            "Allow them back first, then approve their request.",
        ),
        Reason::DisplayLimit => (
            "This table already has as many screens paired as it allows.",
            "Unpair one screen in the lobby, then show a new code on this one.",
        ),
        Reason::StaleRevision | Reason::NotOpenable | Reason::OperationReused => {
            ("That has already changed.", "Showing the latest.")
        }
        Reason::NotManager => ("Only the host can do that.", "Ask the host."),
        Reason::NotFunded => (
            "There is not enough credit to open a table.",
            "Add credit, then try again.",
        ),
        Reason::IntentOpen => ("A change is in progress.", "This page updates by itself."),
        Reason::AccountClosing => (
            "This account is being closed.",
            "Sign in again to reopen it before joining or hosting tables.",
        ),
        Reason::EmailUnverified => (
            "Verify your email address first.",
            "Open the link we emailed you, or send a new one from your dashboard.",
        ),
    };
    Problem { what, fix }
}

pub const fn device_name(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::Phone => "Phone",
        DeviceKind::Tablet => "Tablet",
        DeviceKind::Desktop => "Computer or TV browser",
        DeviceKind::Unknown => "Unrecognised device",
    }
}

pub const fn category_name(category: StatementCategory) -> &'static str {
    match category {
        StatementCategory::TableTime => "Active table time",
        StatementCategory::Narration => "Spoken narration",
        StatementCategory::SceneImage => "Scene picture",
        StatementCategory::Portrait => "Character portrait",
        StatementCategory::Music => "Music",
        StatementCategory::Purchase => "Credit added",
        StatementCategory::TrialCredit => "Free play credit",
        StatementCategory::GoodwillCredit => "Credit from support",
        StatementCategory::TechnicalCredit => "Technical problem, credited",
        StatementCategory::Refund => "Refund to your card",
    }
}

pub const fn line_status(status: LineStatus) -> &'static str {
    match status {
        LineStatus::Settled => "Final",
        LineStatus::Provisional => "Provisional: can only go down",
        LineStatus::Pending => "Pending",
        LineStatus::Refunded => "Refunded",
    }
}

/// Shown on the add-credit screen when the browser would not keep, read or drop the payment
/// reference: a reload cannot resume this payment, so the person must not start another.
pub const CHECKOUT_REFERENCE_NOT_KEPT: Problem = Problem {
    what: "Your browser would not keep a reference to this payment.",
    fix: concat!(
        "Stay on this tab until the payment page opens. If you leave or reload, ",
        "check your payment history before paying again so nothing is charged twice."
    ),
};

/// Under the staff set-up form.
pub const STAFF_SECRET_NOTE: &str = concat!(
    "Keep this key private. Anyone with it can make your codes. ",
    "If you lose your phone, ask the account owner to reset your authenticator."
);

pub const fn capability_name(capability: OperatorCapability) -> &'static str {
    match capability {
        OperatorCapability::SupportInspect => "Inspect",
        OperatorCapability::Refund => "Refund",
        OperatorCapability::GoodwillCredit => "Goodwill credit",
        OperatorCapability::DisputeResponse => "Disputes",
        OperatorCapability::ProviderControl => "Providers",
        OperatorCapability::ContentReview => "Review",
        OperatorCapability::AuditInspect => "Audit log",
        OperatorCapability::EmailReveal => "Full emails",
        OperatorCapability::AccountRestriction => "Suspend",
        OperatorCapability::SessionTerminate => "Sign out",
        OperatorCapability::ProfileReset => "Reset profile",
        OperatorCapability::AccountDeletion => "Delete accounts",
        OperatorCapability::AccountRestore => "Restore accounts",
        OperatorCapability::ActionReverse => "Reverse actions",
        OperatorCapability::LinkResend => "Re-send links",
        OperatorCapability::ChildDeletion => "Child deletion",
        OperatorCapability::TableInspect => "Live tables",
        OperatorCapability::TableControl => "Table control",
    }
}

/// Why an account cannot close yet, for staff: what is outstanding (the customer's own wording
/// is in `settings::closure_blocker`, in the second person).
pub fn staff_closure_blocker(blocker: &crate::wire::ClosureBlocker) -> String {
    use crate::wire::ClosureBlocker;
    match blocker {
        ClosureBlocker::HostsActiveCampaign { campaign_name } => format!(
            "The account hosts an active campaign: {campaign_name}. It must be handed over or \
             finished first."
        ),
        ClosureBlocker::PurchasedBalance {
            amount_micro_dollars,
        } => format!(
            "{} of purchased credit is unspent. A refund is decided first.",
            crate::money::balance(*amount_micro_dollars)
        ),
        ClosureBlocker::PendingHolds {
            amount_micro_dollars,
        } => format!(
            "{} is held for pending work. It must settle first.",
            crate::money::balance(*amount_micro_dollars)
        ),
        ClosureBlocker::OpenDispute => {
            "A payment dispute is open. It must be resolved first.".to_owned()
        }
    }
}

pub const fn ledger_kind(kind: LedgerKind) -> &'static str {
    match kind {
        LedgerKind::Purchase => "Purchase",
        LedgerKind::TrialGrant => "Trial grant",
        LedgerKind::GoodwillCredit => "Goodwill credit",
        LedgerKind::Usage => "Usage",
        LedgerKind::Refund => "Refund",
        LedgerKind::DisputeHold => "Dispute hold",
    }
}

pub const fn dispute_status(status: DisputeStatus) -> &'static str {
    match status {
        DisputeStatus::NeedsResponse => "Needs a response",
        DisputeStatus::UnderReview => "Under review by the card company",
        DisputeStatus::Won => "Won",
        DisputeStatus::Lost => "Lost",
    }
}

pub const fn reconciliation_kind(kind: ReconciliationKind) -> &'static str {
    match kind {
        ReconciliationKind::ProcessorCapture => "Processor capture",
        ReconciliationKind::ProcessorRefund => "Processor refund",
        ReconciliationKind::Payout => "Payout",
        ReconciliationKind::SupplierUsage => "Supplier usage",
        ReconciliationKind::AgedReservation => "Reservation held too long",
    }
}

pub const fn provider_health(health: ProviderHealth) -> &'static str {
    match health {
        ProviderHealth::Healthy => "Healthy",
        ProviderHealth::Degraded => "Degraded",
        ProviderHealth::Paused => "Paused by an operator",
    }
}

pub const fn review_flag(flag: ReviewFlag) -> &'static str {
    match flag {
        ReviewFlag::PossibleRealPerson => "May show a real person",
        ReviewFlag::PossibleExplicitContent => "May be explicit",
        ReviewFlag::ScreenUnavailable => "Automatic screen was unavailable",
    }
}

/// The reverse confirm step's title and what it does, by the row's action
/// (`planning/admin-controls.md` section 13).
pub const fn reverse_words(action: AuditAction) -> (&'static str, &'static str) {
    match action {
        AuditAction::Suspended => (
            "Reverse this suspension",
            "Ends this suspension now. The person signs in again; signed-out sessions do not come \
             back.",
        ),
        AuditAction::Unsuspended => (
            "Reverse this unsuspension",
            "Suspends the account again and signs it out everywhere.",
        ),
        AuditAction::AccountClosed => (
            "Reverse this deletion",
            "Reopens the account and cancels its scheduled deletion. If the holder asked for the \
             deletion, their request is no longer being carried out: tell them.",
        ),
        _ => (
            "Reverse this action",
            "Undoes this action. The server checks whether it can be undone.",
        ),
    }
}

pub const fn audit_action(action: AuditAction) -> &'static str {
    match action {
        AuditAction::Refund => "Refund",
        AuditAction::GoodwillCredit => "Goodwill credit",
        AuditAction::DisputeEvidence => "Dispute evidence",
        AuditAction::ProviderPaused => "Provider paused",
        AuditAction::ProviderResumed => "Provider resumed",
        AuditAction::ReviewApproved => "Review approved",
        AuditAction::ReviewRejected => "Review rejected",
        AuditAction::EmailViewed => "Email viewed",
        AuditAction::SignInSessionRevoked => "Sign-in session revoked",
        AuditAction::AssetHeld => "Asset held",
        AuditAction::AssetReleased => "Asset released",
        AuditAction::Suspended => "Account suspended",
        AuditAction::Unsuspended => "Suspension ended",
        AuditAction::SignedOutEverywhere => "Signed out everywhere",
        AuditAction::LinkResent => "Link sent again",
        AuditAction::ProfileReset => "Profile reset",
        AuditAction::AccountClosed => "Account deleted (closing)",
        AuditAction::AccountRestored => "Account restored",
        AuditAction::ChildAccountDeleted => "Child account deleted",
        AuditAction::SignupFlagCleared => "Sign-up reviewed",
        AuditAction::SuspensionRecordViewed => "Suspension record looked up",
        AuditAction::SuspensionRecordErased => "Suspension record erased",
        AuditAction::StaffGranted => "Staff access granted",
        AuditAction::StaffRevoked => "Staff access revoked",
        AuditAction::StaffEnrolment => "Authenticator set-up",
        AuditAction::StaffSecondStep => "Staff second step",
        AuditAction::TableRestarted => "Table restarted",
        AuditAction::TableStopped => "Table stopped",
        AuditAction::TableClosed => "Table closed",
        AuditAction::Other => "Other staff action",
    }
}

pub const fn table_health_label(health: crate::wire::TableHealth) -> &'static str {
    use crate::wire::TableHealth;
    match health {
        TableHealth::LoopDown => "Loop down",
        TableHealth::Unresponsive => "Unresponsive",
        TableHealth::Stopping => "Stopping",
        TableHealth::Crashed => "Crashed",
        TableHealth::WaitingOnFunding => "Waiting on funding",
        TableHealth::Restarting => "Restarting",
        TableHealth::Starting => "Starting",
        TableHealth::Draining => "Draining",
        TableHealth::Running => "Running",
    }
}

pub const fn asset_kind_name(kind: crate::wire::AssetKind) -> &'static str {
    match kind {
        crate::wire::AssetKind::Portrait => "Portrait",
        crate::wire::AssetKind::Scene => "Scene picture",
        crate::wire::AssetKind::Music => "Music",
        crate::wire::AssetKind::Video => "Video",
    }
}

pub const fn asset_hold_name(state: crate::wire::AssetHoldState) -> &'static str {
    match state {
        crate::wire::AssetHoldState::Ready => "Ready",
        crate::wire::AssetHoldState::Held => "On hold",
        crate::wire::AssetHoldState::Retained => "Kept for retention",
    }
}
