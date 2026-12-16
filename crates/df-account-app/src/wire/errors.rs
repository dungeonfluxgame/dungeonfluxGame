use serde::{Deserialize, Serialize};

use crate::wire_campaign::Reason;

/// Why a request was refused, closed so the app can say what happened and what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// No valid session; sign in again.
    SignedOut,
    /// Signed in, but this needs a capability the account does not hold.
    Forbidden,
    /// The email address is not verified yet.
    NotVerified,
    /// The request failed the CSRF, origin or content-type check.
    CsrfRefused,
    Throttled,
    /// Missing, or belonging to someone else (indistinguishable on purpose).
    NotFound,
    /// A field was refused; `refusal` says which and why.
    Invalid,
    /// The form was open too long or was sent twice with different fields.
    StaleForm,
    /// Nothing changed; trying again later is safe.
    Unavailable,
    /// Too much work in flight; trying again shortly is safe.
    Busy,
    /// A change may or may not have happened; look before repeating it.
    UnknownOutcome,
}

/// A refused field value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    EmailEmpty,
    EmailTooLong,
    EmailMalformed,
    PasswordTooShort,
    PasswordTooLong,
    PasswordMatchesEmail,
    PasswordCommon,
    PasswordMismatch,
    WrongPassword,
    ReauthenticationRequired,
    AdultRequired,
    UsResidentRequired,
    TermsRequired,
    DisplayNameTooLong,
    DisplayNameControlCharacter,
    AmountOutOfRange,
    /// The host's credit does not cover the table's spending limit; adding credit recovers it.
    InsufficientCredit,
    /// More than one way to pay is offered and none was chosen, or the one named is not offered.
    MethodNotChosen,
    /// The payment page of this attempt can no longer be used: it expired, was closed, or was
    /// never issued and its window passed. A new attempt starts from a fresh operation.
    CheckoutEnded,
    ReasonRequired,
    ReasonTooLong,
    SupportCaseRequired,
    CeilingOutOfRange,
    ConfirmationRequired,
    ConsentRequired,
    CampaignNameRequired,
    CampaignNameTooLong,
    AdventureRequired,
    ContentRatingRequired,
    SeatsOutOfRange,
    /// Play now's price or spending limit is no longer the one the customer was shown.
    PriceChanged,
    /// Another table (an unstarted lobby) is open, so a different adventure was not started; the
    /// host may close it and start the other.
    TableAlreadyOpen,
    /// The open table has started, so it cannot be replaced; the host resumes it.
    TableRunning,
    /// This Play now's table was not opened because another opened first and was withdrawn; the
    /// host presses Play now again.
    TableWithdrawn,
    /// The adventure is not in the catalog.
    AdventureUnavailable,
    CodeRequired,
    /// More lines or veils than a table keeps, or one that is empty or too long.
    SafetyEntriesOutOfRange,
    /// A humour level outside 0 to 3.
    HumourOutOfRange,
    /// Staff two-step: the code is wrong, already used or too old.
    StaffCodeRefused,
    /// Staff two-step: the sign-in is too old to show the set-up code; sign in again.
    StaffSignInAgain,
    /// Staff two-step: five wrong codes in 15 minutes; wait and try again.
    StaffThrottled,
    /// Staff two-step: too many wrong codes; the account owner must reset the authenticator.
    StaffLocked,
    /// Staff two-step: the set-up link is not valid (used, expired, replaced or someone else's).
    StaffLinkInvalid,
    /// The staff roles file is missing or broken (`planning/admin-controls.md` section 1).
    StaffRolesUnavailable,
    /// Staff suspended this account; sign-in is refused (`planning/admin-controls.md` section 4).
    AccountSuspended,
    /// Staff action: not on your own account.
    StaffActionOnSelf,
    /// Staff action: not on a staff account (the server command changes staff).
    StaffActionOnStaff,
    /// Staff action: too many destructive actions in the last hour.
    StaffHourlyLimit,
    /// Staff action: the account is already suspended, or the suspension shown has ended.
    SuspensionChanged,
    /// Re-send: the address is already verified.
    AlreadyVerifiedAddress,
    /// Staff action: this request was refused before and nothing changed; start a new one.
    StaffActionRefusedBefore,
    /// Reset profile: choose at least one part to reset.
    ProfileResetNothingChosen,
    /// Delete account: money or a hosted campaign is outstanding (listed on the account page).
    ClosureBlocked,
    /// Restore: the account is not closing, or its window has ended.
    AccountNotClosing,
    /// Restore: the account is suspended; end the suspension first.
    StaffUnsuspendFirst,
    /// The request date is not a real date, or is in the future.
    RequestDateInvalid,
    /// Child deletion: confirm that the account belongs to a child and must be deleted now.
    ChildDeletionNotConfirmed,
    /// Mark reviewed: the account has no open sign-up flag.
    NoSignupFlag,
    /// Reverse: this row is not an applied suspend, unsuspend or staff deletion of an account
    /// (`planning/admin-controls.md` section 13).
    NotReversible,
    /// Reverse: the row was reversed already, or the account changed since; nothing changed.
    ReverseSuperseded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
    /// Why a campaign request was refused (S1's closed set); beside `code`, never instead of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

impl ApiError {
    pub const fn of(code: ErrorCode) -> Self {
        Self {
            code,
            refusal: None,
            reason: None,
        }
    }

    pub const fn refused(refusal: Refusal) -> Self {
        Self {
            code: ErrorCode::Invalid,
            refusal: Some(refusal),
            reason: None,
        }
    }

    pub const fn because(code: ErrorCode, reason: Reason) -> Self {
        Self {
            code,
            refusal: None,
            reason: Some(reason),
        }
    }
}
