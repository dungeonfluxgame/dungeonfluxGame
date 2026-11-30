//! Every sentence the app shows about an outcome: what happened and what to do next (plan 11; the
//! UX clarity bar). One table per closed set, so a new error code or refusal cannot ship silent.

mod auth_locale;
pub use auth_locale::{AuthText, auth, sent_to};

/// The language of the sign-in screens: the public site's, chosen by `?lang=` on the address and
/// kept for the browser session. English is the source and the default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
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
        ApiError, AuditAction, CheckoutStatus, DeviceKind, DisputeStatus, ErrorCode, LedgerKind,
        LineStatus, OperatorCapability, PacePreset, ProviderHealth, Quantity, ReconciliationKind,
        Refusal, ReviewFlag, StatementCategory,
    },
    wire_campaign::{
        CampaignRole, PlacementFailureKey, Reason, StartBlocker, StartReasonKey, StartStage,
    },
};

/// Whether a screen is one of the translated ones (sign-in, sign-up, verification, reset and
/// signed-out). Everything after sign-in is English.
pub const fn is_localized(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::SignUp(_)
            | Screen::SignIn(_)
            | Screen::VerifyPending(_)
            | Screen::VerifyConfirm(_)
            | Screen::Forgot(_)
            | Screen::Reset(_)
            | Screen::SignedOut
    )
}

/// The language the page is in right now: the chosen one on a translated screen, English on every
/// other (the signed-in site is not translated, and `<html lang>` must say so).
pub fn page_language(screen: &Screen, chosen: Lang) -> Lang {
    if is_localized(screen) {
        chosen
    } else {
        Lang::En
    }
}

/// What happened, and what the person can do about it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
            "Reload this page to see the current state before trying again, so nothing happens twice. A payment you were starting is kept and resumes under the same reference.",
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
        Refusal::AdultRequired => "DungeonFlux is for adults. Confirm that you are 18 or older.",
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
            "That payment page is no longer open. Nothing was charged; choose an amount to start again."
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
        Refusal::AdultRequired => Field::IsAdult,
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
        | Refusal::StaffActionRefusedBefore => return None,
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

/// The browser tab title in the language of the page (the translated screens only).
pub fn title_in(screen: &Screen, lang: Lang) -> String {
    let translated = match screen {
        Screen::SignUp(_) => Some(AuthText::SignUpTitle),
        Screen::SignIn(_) => Some(AuthText::SignIn),
        Screen::VerifyPending(_) => Some(AuthText::CheckEmail),
        Screen::VerifyConfirm(_) => Some(AuthText::VerifyTitle),
        Screen::Forgot(_) => Some(AuthText::ResetTitle),
        Screen::Reset(_) => Some(AuthText::ChoosePasswordTitle),
        Screen::SignedOut => Some(AuthText::SignedOutTitle),
        _ => None,
    };
    if let Some(text) = translated {
        return format!("{} | DungeonFlux", auth(lang, text));
    }
    let name = match screen {
        Screen::Integration(_) => "Integrations",
        Screen::Booting => "Loading",
        Screen::BootFailed(_) => "Cannot reach DungeonFlux",
        Screen::Landing => "Get $10 of free play",
        Screen::SignUp(_) => "Create your account",
        Screen::SignIn(_) => "Sign in",
        Screen::VerifyPending(_) => "Check your email",
        Screen::VerifyConfirm(_) => "Verify your email",
        Screen::Forgot(_) => "Reset your password",
        Screen::Reset(_) => "Choose a new password",
        Screen::SignedOut => "Signed out",
        Screen::Dashboard(_) => "Your tables",
        Screen::AddCredit(_) => "Add credit",
        Screen::CreditReturn(_) => "Payment status",
        Screen::Funding(_) => SPENDING_LIMITS_TITLE,
        Screen::Statements(_) => "Credit",
        Screen::PlaySessions(_) => PLAY_HISTORY_TITLE,
        Screen::Assets(_) => "Assets",
        Screen::Settings(_) => ACCOUNT_TITLE,
        Screen::Campaign(_) => "Campaign",
        Screen::Lobby(_) => "Lobby",
        Screen::Play(_) | Screen::LauncherNew(_) => "Game launcher",
        Screen::Join(_) => "Join a table",
        Screen::Admin(_) => "Operator console",
        Screen::NotPermitted => "Not available",
        Screen::SecondStep(_) => "Staff sign-in",
        Screen::StaffEnrol(_) => "Set up two-step sign-in",
        Screen::NotFound => "Page not found",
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

/// What a preset buys (plan 4.3), in the customer's words.
pub const fn preset_description(preset: PacePreset) -> &'static str {
    match preset {
        PacePreset::Story => "Narration and text first, with art the table already has. No video.",
        PacePreset::Immersive => "Spoken voices and new scene pictures from time to time.",
        PacePreset::Cinematic => "More frequent new pictures. Video always asks first.",
        PacePreset::Custom => "You set the most the table may spend in an hour.",
    }
}

pub const fn role_name(role: CampaignRole) -> &'static str {
    match role {
        CampaignRole::Host => "Host",
        CampaignRole::CoHost => "Co-host",
        CampaignRole::Player => "Player",
        CampaignRole::Contributor => "Contributor",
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
            "Ask the host to free a seat, or to send you a contributor invitation, which needs no seat.",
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

/// What a customer is told when the table did not start.
pub const fn table_failure(cause: PlacementFailureKey) -> &'static str {
    match cause {
        PlacementFailureKey::Capacity => "Every table is busy right now.",
        PlacementFailureKey::NotFunded => "There is not enough credit to open a table.",
        PlacementFailureKey::ProviderKeyMissing => {
            "The game service is not ready. Please try again in a little while."
        }
        PlacementFailureKey::ReleaseProblem => "This adventure cannot start right now.",
        PlacementFailureKey::StoreFault | PlacementFailureKey::StoreUnavailable => {
            "The saved game could not be opened safely."
        }
        PlacementFailureKey::Unavailable => "Something went wrong starting the table.",
    }
}

/// The step a starting table is in, in the customer's words.
pub const fn start_stage(stage: StartStage) -> &'static str {
    match stage {
        StartStage::Placing => "Finding a place",
        StartStage::Booting => "Starting the game",
        StartStage::OpeningLobby => "Opening the lobby",
        StartStage::PublishingRoute => "Connecting the screen",
    }
}

/// Why the story could not start yet.
pub const fn start_reason(reason: StartReasonKey) -> &'static str {
    match reason {
        StartReasonKey::NoAdventure => "No adventure is chosen.",
        StartReasonKey::PackInvalid => "The adventure could not be read.",
        StartReasonKey::HeroNotReady => "A hero is not ready.",
        StartReasonKey::OpeningNotReady => "The opening scene is not ready.",
        StartReasonKey::ProviderUnavailable => "The story service is busy.",
        StartReasonKey::StoreUnavailable => "The saved game is not available.",
        StartReasonKey::PreparedStale => "Something changed; the host can try again.",
        StartReasonKey::AuthorityChanged => "The host changed; the new host can start.",
        StartReasonKey::NotFunded => "There is not enough credit.",
        StartReasonKey::FundingBusy => "Credit is being updated; try again in a moment.",
        StartReasonKey::TableClosing => "The table is closing.",
        StartReasonKey::PartyChanged => "The party changed; the host can try again.",
    }
}

pub const fn start_blocker(blocker: StartBlocker) -> &'static str {
    match blocker {
        StartBlocker::NoSeatedMembers => "Nobody has taken a seat yet.",
        StartBlocker::FundingNotReady => "The table's funding is not ready yet.",
        StartBlocker::SessionNotInLobby => "This session is no longer in the lobby.",
        StartBlocker::CampaignArchived => "This campaign is archived.",
    }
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

pub fn quantity(quantity: Quantity) -> Option<String> {
    match quantity {
        Quantity::None => None,
        Quantity::Seconds { seconds } => Some(crate::money::duration(seconds)),
        Quantity::AudioTenthsOfMinute { tenths } => {
            Some(format!("{}.{} audio minutes", tenths / 10, tenths % 10))
        }
        Quantity::Images { count: 1 } => Some("1 picture".to_owned()),
        Quantity::Images { count } => Some(format!("{count} pictures")),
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
    fix: "Stay on this tab until the payment page opens. If you leave or reload, check your payment history before paying again so nothing is charged twice.",
};

/// Said under a paid checkout when a refund or a lost dispute took part of the credit back.
pub fn checkout_partly_taken_back(taken_cents: u32, amount_cents: u32) -> String {
    format!(
        "{} of this payment was refunded or taken back by your card company or PayPal; {} of the credit remains.",
        crate::money::cents(u64::from(taken_cents)),
        crate::money::cents(u64::from(amount_cents.saturating_sub(taken_cents))),
    )
}

pub const fn checkout_status(status: CheckoutStatus) -> Problem {
    let (what, fix) = match status {
        CheckoutStatus::Pending => (
            "We're confirming your payment.",
            "This usually takes a few seconds. You can leave this page; the credit appears once.",
        ),
        CheckoutStatus::Paid => ("Your credit has been added.", ""),
        CheckoutStatus::OnHold => (
            "Your credit is on hold while this payment is under review.",
            "The review is by your card company or PayPal. You cannot spend the credit until it ends; if it goes your way it is released.",
        ),
        CheckoutStatus::Failed => (
            "The payment was not completed, or it was taken back by your card company.",
            "If your card shows a charge for this, contact support; this page cannot promise a refund. You can try again.",
        ),
        CheckoutStatus::Cancelled => (
            "You cancelled the payment. Nothing has been charged.",
            "Choose an amount again whenever you are ready.",
        ),
        CheckoutStatus::Expired => (
            "The payment page timed out. Nothing was charged.",
            "Start again from Add credit.",
        ),
    };
    Problem { what, fix }
}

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
        AuditAction::StaffGranted => "Staff access granted",
        AuditAction::StaffRevoked => "Staff access revoked",
        AuditAction::StaffEnrolment => "Authenticator set-up",
        AuditAction::StaffSecondStep => "Staff second step",
        AuditAction::Other => "Other staff action",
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

/// The account page heading and tab title (the one page for profile, sign-in and security).
pub const ACCOUNT_TITLE: &str = "Account";

pub const DEVELOPER_TOKENS_INTRO: &str =
    "Tokens let your own tools and integrations act for your account.";

pub const CONTINUE_CAMPAIGN: &str = "Continue your campaign";
pub const START_PLAYING: &str = "Start playing";
pub const START_PLAYING_LEDE: &str =
    "Pick an adventure below, press Play now, or join a friend's table with a room code.";
pub const ADVENTURE_DISCLOSURE: &str =
    "Each adventure opens a table. No credit is used until you approve the table's price.";
pub const PLAY_NOW_EXPLAINED: &str = "Play now opens a table. Its price, spending limit and pace are shown first, and credit is used only after you approve them.";
pub const NO_CAMPAIGNS_YET: &str =
    "Your campaigns will appear here once you start or join a table.";

pub const CREDIT_LEDE: &str = "Every charge and credit on your account, newest first.";
pub const NO_STATEMENT_MATCHES: &str = "Nothing matches these filters.";
pub const CSV_LOADED_ROWS_ONLY: &str =
    "The file holds only the rows loaded above; press Show older first to include earlier ones.";

pub const fn range_error(error: crate::state::RangeError) -> &'static str {
    match error {
        crate::state::RangeError::FromNotADate => "Choose a real date for From.",
        crate::state::RangeError::ToNotADate => "Choose a real date for To.",
        crate::state::RangeError::Reversed => "The From date must not be after the To date.",
    }
}

pub const GOOGLE_FIRST: &str =
    "Confirm with Google first (the Sign-in methods panel has the button), then come back here.";

/// The play history page heading, tab title and navigation label: one name everywhere.
pub const PLAY_HISTORY_TITLE: &str = "Play history";
pub const NO_ASSETS_YET: &str =
    "Nothing has been made yet. Pictures, music and video from your tables will appear here.";
/// The spending-limits page: its heading and its tab in the Credit section.
pub const SPENDING_LIMITS_TITLE: &str = "Spending limits";

pub const fn asset_kind_plural(kind: crate::wire::AssetKind) -> &'static str {
    match kind {
        crate::wire::AssetKind::Portrait => "portraits",
        crate::wire::AssetKind::Scene => "scene pictures",
        crate::wire::AssetKind::Music => "music tracks",
        crate::wire::AssetKind::Video => "videos",
    }
}

pub const EXPORT_NOT_REQUESTED: &str = "No download requested yet.";
pub const EXPORT_PREPARING: &str =
    "We're preparing your download. This page checks by itself; you can stay here or come back.";
/// Said once the automatic checks have all finished (or failed): it no longer claims to check.
pub const EXPORT_PREPARING_STOPPED: &str =
    "We're preparing your download. This page has stopped checking; press Check again.";
/// Said when a status check could not reach the server: the page does not claim to be checking.
pub const EXPORT_CHECK_FAILED: &str =
    "We couldn't check the status of your download. Press Check again.";
pub const EXPORT_READY: &str = "Your download is ready.";
/// Said when the browser was asked to save the file. A page cannot see whether it did.
pub const EXPORT_DOWNLOAD_TRIGGERED: &str =
    "Your download should start now. If it didn't, try again.";
pub const EXPORT_DOWNLOAD_REFUSED: &str =
    "Your browser would not start the download. Check its download settings and try again.";
