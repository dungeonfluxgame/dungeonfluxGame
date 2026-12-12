//! Pure caller-supplied identity, recovery ordering, exact units, and nonsecret provenance.
//! Valid values confer no authentication, permissions, issuance, or build approval.
//!
//! Different identity kinds cannot be substituted:
//! ```compile_fail
//! use df_types::{MemberId, SessionId};
//! fn session_only(_: SessionId) {}
//! session_only(MemberId::from_bytes(&[1; 16]).unwrap());
//! ```
//! Text constructors preserve the same kind boundary:
//! ```compile_fail
//! use df_types::{MemberId, SessionId};
//! fn session_only(_: SessionId) {}
//! session_only(MemberId::from_hex("01010101010101010101010101010101").unwrap());
//! ```
//! A payer's account is not their tenant:
//! ```compile_fail
//! use df_types::{AccountId, TenantId};
//! fn tenant_only(_: TenantId) {}
//! tenant_only(AccountId::from_bytes(&[1; 16]).unwrap());
//! ```
mod duration;
pub mod fnv1a;
pub mod hex;
mod identity;
mod locale;
mod money;
mod provenance;
#[cfg(not(target_arch = "wasm32"))]
pub mod regular_file;
mod revision;

pub use duration::saturating_millis;
pub use fnv1a::Fnv1a64;
pub use identity::{
    AccountId, CampaignId, CheckoutId, ClientBindingId, IdentityError, MemberId, OperationId,
    OperatorId, PaidInvoiceId, PriceVersion, RunId, SessionId, SubscriptionId, TenantId,
    TextIdentityError, WebSessionId,
};
pub use locale::{LocaleTag, LocaleTagError};
pub use money::{
    Currency, LiabilityRate, MICRO_DOLLARS_PER_CENT, MICRO_DOLLARS_PER_DOLLAR, Money, MoneyError,
    Usage, UsageUnit,
};
pub use provenance::{
    BuildIdentity, BuildIdentityError, BuildRevision, RevisionLabel, RevisionLabelError,
};
pub use revision::{RecoveryEpoch, RevisionError, SessionRevision};
