//! The JSON API of the account web app under `/app/api/`, and the bundle it is served with at
//! `/app/` (coordinator decisions 28 and 29).
//!
//! The browser app (`df-account-app`) is the only client. This module authenticates through
//! `CustomerService`, guards every mutation (`guard`), and reaches everything it does not own
//! through consumer-owned ports (`ports`): finance (F), the processor checkout (B), campaigns
//! (S1), operators (B) and the review queue (O2). The server decides every permission; a
//! customer never receives an operator type, and customer replies have no field for a table
//! fee, a multiplier or a provider price (decision 26).

mod admin;
mod auth;
mod campaign;
mod customer;
mod ids;
mod oauth;
mod router;
mod session;
pub mod staff;
mod state;
mod static_files;
mod table;

pub mod adventures;
pub mod guard;
pub mod ports;
pub mod table_origin;

#[cfg(any(test, feature = "test-fakes"))]
pub mod fakes;

pub use router::{api_router, router};
pub use state::{AppApiState, DispatchScope, DispatchedWork, TableTasks};
pub use static_files::router_for_bundle;
pub use table_origin::{LinkRefusal, TableOrigin, TableOriginError};

/// Composes the account API with its bundle for a server that supplies real service adapters.
/// `table_origin` is where tables live (`TableOrigin::none()` until one is configured: then no
/// table is ever shown ready). Also returns the table work the API runs, which the server ends
/// at shutdown (`TableTasks::shutdown`).
pub fn compose<S, M, P>(
    service: df_customer::CustomerService<S, M>,
    origin: crate::PortalOrigin,
    ports: std::sync::Arc<P>,
    table_origin: TableOrigin,
    bundle_directory: impl Into<std::path::PathBuf>,
) -> (axum::Router, std::sync::Arc<TableTasks>)
where
    S: df_customer::AccountStore,
    M: df_customer::EmailSender,
    P: ports::Ports,
{
    let state = AppApiState::new(service, origin, ports).with_table_origin(table_origin);
    let tasks = state.table_tasks();
    (router(state, bundle_directory), tasks)
}

#[cfg(test)]
mod tests;
