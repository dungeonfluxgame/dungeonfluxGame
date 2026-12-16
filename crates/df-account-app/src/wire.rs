//! The JSON contract between the account app and its server API (`df-portal` `app_api`).
//!
//! Customer types carry only what is paid (coordinator decision 26): pace price per table-hour,
//! estimates, maximums, actual charges per line and balances. They have no field for the table
//! fee, the multiplier or a provider price, so a customer reply cannot leak one. Operator types
//! (`Admin*`, `LedgerEntry`) keep the full breakdown. Money is integer micro-dollars or cents.

mod admin;
mod admin_ops;
mod auth;
mod billing;
mod errors;
mod settings;
mod tables;

#[cfg(test)]
mod tests;

pub use admin::*;
pub use admin_ops::*;
pub use auth::*;
pub use billing::*;
pub use errors::*;
pub use settings::*;
pub use tables::*;

/// Every API path starts with this.
pub const API_PREFIX: &str = "/app/api";
pub const CURRENT_TERMS_VERSION: &str = "terms-2026-10";
/// The header every mutating request carries its CSRF token in.
pub const CSRF_HEADER: &str = "x-df-csrf";
/// The CSRF form name the API's tokens are derived for.
pub const CSRF_FORM: &str = "app-api";
/// The header the display device calls (redeem, renew) carry instead of a CSRF token. A custom
/// header forces a CORS preflight the server never answers (S1 8.5 step 4).
pub const DEVICE_HEADER: &str = "x-df-device";
/// Longest operator reason accepted (B plan 10.1).
pub const MAXIMUM_REASON_CHARS: usize = 500;

fn default_closure_state() -> ClosureState {
    ClosureState::Open
}
