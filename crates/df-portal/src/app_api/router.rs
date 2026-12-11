//! The routes of the account app's API under `/app/api/` and the bundle under `/app/`. Paths are
//! exactly those `df_account_app::api::ApiCall::request` produces.

use std::path::PathBuf;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{any, get, post},
};

use df_customer::{AccountStore, EmailSender};

use super::{
    admin, auth, campaign, customer,
    guard::{MAXIMUM_BODY_BYTES, api_headers},
    oauth,
    ports::{Ports, TablePlacement},
    session,
    state::AppApiState,
    static_files::router_for_bundle,
    table,
};

fn account_routes<S: AccountStore, M: EmailSender, P: Ports>() -> Router<AppApiState<S, M, P>> {
    Router::new()
        .route("/app/api/oauth/google/start", post(oauth::start::<S, M, P>))
        .route(
            "/app/api/oauth/google/callback",
            get(oauth::callback::<S, M, P>).layer(middleware::from_fn(oauth::callback_headers)),
        )
        .route(
            "/app/api/oauth/google/unlink",
            post(oauth::unlink::<S, M, P>),
        )
        .route("/app/oauth/error/{reason}", get(oauth::error))
        .route("/app/api/session", get(session::get_session::<S, M, P>))
        .route(
            "/app/api/table-token",
            post(session::mint_table_token::<S, M, P>),
        )
        .route(
            "/app/api/live-session",
            post(session::create_live_session::<S, M, P>),
        )
        .route("/app/api/operation", get(session::get_operation::<S, M, P>))
        .route("/app/api/sign-up", post(auth::sign_up::<S, M, P>))
        .route("/app/api/sign-in", post(auth::sign_in::<S, M, P>))
        .route("/app/api/sign-out", post(auth::sign_out::<S, M, P>))
        .route("/app/api/verify-email", post(auth::verify_email::<S, M, P>))
        .route(
            "/app/api/verify-email/resend",
            post(auth::resend_verification::<S, M, P>),
        )
        .route(
            "/app/api/password/forgot",
            post(auth::forgot_password::<S, M, P>),
        )
        .route(
            "/app/api/password/reset",
            post(auth::reset_password::<S, M, P>),
        )
        .route("/app/api/overview", get(customer::overview::<S, M, P>))
        .route(
            "/app/api/credit/offers",
            get(customer::credit_offers::<S, M, P>),
        )
        .route(
            "/app/api/credit/checkouts",
            post(customer::create_checkout::<S, M, P>),
        )
        .route(
            "/app/api/credit/checkouts/{checkout_id}",
            get(customer::checkout_status::<S, M, P>),
        )
        .route("/app/api/funding", get(customer::funding::<S, M, P>))
        .route("/app/api/funding/pace", post(customer::set_pace::<S, M, P>))
        .route(
            "/app/api/funding/allocate",
            post(customer::allocate::<S, M, P>),
        )
        .route("/app/api/statements", get(customer::statements::<S, M, P>))
        .route(
            "/app/api/account-stats",
            get(customer::account_stats::<S, M, P>),
        )
        .route(
            "/app/api/play-sessions",
            get(customer::play_sessions::<S, M, P>),
        )
        .route("/app/api/assets", get(customer::assets::<S, M, P>))
        .route("/app/api/settings", get(customer::settings::<S, M, P>))
        .route(
            "/app/api/settings/profile",
            post(customer::save_profile::<S, M, P>),
        )
        .route(
            "/app/api/settings/email",
            post(customer::change_email::<S, M, P>),
        )
        .route(
            "/app/api/settings/password",
            post(customer::change_password::<S, M, P>),
        )
        .route(
            "/app/api/settings/preferences",
            post(customer::save_preferences::<S, M, P>),
        )
        .route(
            "/app/api/settings/export",
            post(customer::request_export::<S, M, P>),
        )
        .route(
            "/app/api/settings/export/download",
            post(customer::download_export::<S, M, P>),
        )
        .route(
            "/app/api/settings/sessions/revoke",
            post(customer::revoke_session::<S, M, P>),
        )
        .route(
            "/app/api/settings/sessions/revoke-others",
            post(customer::revoke_other_sessions::<S, M, P>),
        )
        .route(
            "/app/api/settings/sessions/revoke-all",
            post(customer::revoke_all_sessions::<S, M, P>),
        )
        .route(
            "/app/api/settings/close",
            post(customer::close_account::<S, M, P>),
        )
}

fn admin_routes<S: AccountStore, M: EmailSender, P: Ports>() -> Router<AppApiState<S, M, P>> {
    Router::new()
        .route("/app/api/admin/summary", get(admin::summary::<S, M, P>))
        .route("/app/api/admin/accounts", get(admin::accounts::<S, M, P>))
        .route(
            "/app/api/admin/accounts/{account_id}",
            get(admin::account::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/sessions/revoke",
            post(admin::revoke_account_session::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/suspend",
            post(admin::suspend::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/unsuspend",
            post(admin::unsuspend::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/sign-out-everywhere",
            post(admin::sign_out_everywhere::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/resend-link",
            post(admin::resend_link::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/reset-profile",
            post(admin::reset_profile::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/delete",
            post(admin::delete_account::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/restore",
            post(admin::restore_account::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/delete-child",
            post(admin::delete_child_account::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/clear-signup-flag",
            post(admin::clear_signup_flag::<S, M, P>),
        )
        .route(
            "/app/api/admin/suspension-records/lookup",
            post(admin::suspension_record::<S, M, P>),
        )
        .route(
            "/app/api/admin/suspension-records/erase",
            post(admin::erase_suspension_record::<S, M, P>),
        )
        .route(
            "/app/api/admin/audit/{audit_id}/reverse",
            post(admin::reverse_action::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/assets/{asset_id}/hold",
            post(admin::hold_asset::<S, M, P>),
        )
        .route(
            "/app/api/admin/accounts/{account_id}/assets/{asset_id}/release",
            post(admin::release_asset::<S, M, P>),
        )
        .route("/app/api/admin/refunds", post(admin::refund::<S, M, P>))
        .route(
            "/app/api/admin/credits",
            post(admin::goodwill_credit::<S, M, P>),
        )
        .route("/app/api/admin/disputes", get(admin::disputes::<S, M, P>))
        .route(
            "/app/api/admin/account-reviews",
            get(admin::account_reviews::<S, M, P>),
        )
        .route(
            "/app/api/admin/disputes/{dispute_id}/evidence",
            post(admin::dispute_evidence::<S, M, P>),
        )
        .route(
            "/app/api/admin/reconciliation",
            get(admin::reconciliation::<S, M, P>),
        )
        .route("/app/api/admin/providers", get(admin::providers::<S, M, P>))
        .route(
            "/app/api/admin/providers/{provider_id}/pause",
            post(admin::pause_provider::<S, M, P>),
        )
        .route(
            "/app/api/admin/providers/{provider_id}/resume",
            post(admin::resume_provider::<S, M, P>),
        )
        .route("/app/api/admin/review", get(admin::review_queue::<S, M, P>))
        .route(
            "/app/api/admin/review/{item_id}/decision",
            post(admin::decide_review::<S, M, P>),
        )
        .route("/app/api/admin/audit", get(admin::audit::<S, M, P>))
        .route("/app/api/admin/tables", get(admin::tables::<S, M, P>))
        .route(
            "/app/api/admin/tables/{session_id}",
            get(admin::table_detail::<S, M, P>),
        )
        .route(
            "/app/api/admin/tables/{session_id}/restart",
            post(admin::restart_table::<S, M, P>),
        )
        .route(
            "/app/api/admin/tables/{session_id}/stop",
            post(admin::stop_table::<S, M, P>),
        )
        .route(
            "/app/api/admin/tables/{session_id}/close",
            post(admin::close_table::<S, M, P>),
        )
        .route(
            "/app/api/admin/pricing/margin",
            get(admin::pricing_margin::<S, M, P>).post(admin::set_pricing_margin::<S, M, P>),
        )
}

fn campaign_routes<S: AccountStore, M: EmailSender, P: Ports>() -> Router<AppApiState<S, M, P>> {
    Router::new()
        .route("/app/api/campaigns", get(campaign::dashboard::<S, M, P>))
        .route(
            "/app/api/campaigns/play-now",
            post(campaign::play_now::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/drafts",
            any(|| async { axum::http::StatusCode::NOT_FOUND }),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/settings",
            get(campaign::campaign_settings::<S, M, P>)
                .put(campaign::save_campaign_settings::<S, M, P>),
        )
        .route(
            "/app/api/staff/enrolment",
            post(super::staff::reveal::<S, M, P>),
        )
        .route(
            "/app/api/staff/enrolment/confirm",
            post(super::staff::confirm::<S, M, P>),
        )
        .route(
            "/app/api/staff/second-step",
            post(super::staff::second_step::<S, M, P>),
        )
        .route("/app/api/staff", get(super::staff::list::<S, M, P>))
        .route(
            "/app/api/campaigns/{campaign_id}/launcher-settings",
            get(campaign::launcher_settings::<S, M, P>)
                .put(campaign::save_launcher_settings::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}",
            get(campaign::campaign::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/invitations",
            post(campaign::create_invitation::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/invitations/{invitation_id}/revoke",
            post(campaign::revoke_invitation::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/code/rotate",
            post(campaign::rotate_code::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/requests/{request_id}/approve",
            post(campaign::approve_request::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/requests/{request_id}/deny",
            post(campaign::deny_request::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/leave",
            post(campaign::leave::<S, M, P>),
        )
        .route(
            "/app/api/campaigns/{campaign_id}/lobby",
            post(campaign::open_lobby::<S, M, P>),
        )
}

fn session_routes<S: AccountStore, M: EmailSender, P: Ports>() -> Router<AppApiState<S, M, P>> {
    Router::new()
        .route(
            "/app/api/sessions/{session_id}/game",
            get(table::game::<S, M, P>).layer(middleware::from_fn(table::read_deadline)),
        )
        .route(
            "/app/api/sessions/{session_id}/open-table",
            post(table::open_table::<S, M, P>).layer(middleware::from_fn(table::action_deadline)),
        )
        .route(
            "/app/api/sessions/{session_id}/restart",
            post(table::restart_table::<S, M, P>)
                .layer(middleware::from_fn(table::action_deadline)),
        )
        .route(
            "/app/api/sessions/{session_id}/lobby",
            get(campaign::lobby::<S, M, P>),
        )
        .route(
            "/app/api/sessions/{session_id}/lobby/start",
            post(table::lobby_start_disabled::<S, M, P>),
        )
        .route(
            "/app/api/sessions/{session_id}/lobby/funding/consent",
            post(campaign::consent_host_credit::<S, M, P>),
        )
        .route(
            "/app/api/sessions/{session_id}/lobby/cancel",
            post(campaign::cancel_host_lobby::<S, M, P>),
        )
}

fn join_and_display_routes<S: AccountStore, M: EmailSender, P: Ports>()
-> Router<AppApiState<S, M, P>> {
    Router::new()
        .route(
            "/app/api/join/pending",
            get(campaign::join_pending::<S, M, P>),
        )
        .route(
            "/app/api/join/preview",
            post(campaign::join_preview::<S, M, P>),
        )
        .route("/app/api/join/hold", post(campaign::join_hold::<S, M, P>))
        .route(
            "/app/api/join/accept",
            post(campaign::join_accept::<S, M, P>),
        )
        .route(
            "/app/api/join/code/lookup",
            post(campaign::code_lookup::<S, M, P>),
        )
        .route(
            "/app/api/join/code/request",
            post(campaign::code_request::<S, M, P>),
        )
}

/// The JSON API alone, for composition that serves the bundle itself.
pub fn api_router<S: AccountStore, M: EmailSender, P: Ports>(
    state: AppApiState<S, M, P>,
) -> Router {
    let routes = account_routes::<S, M, P>()
        .route(
            "/app/api/{*missing}",
            any(|| async {
                super::guard::ApiFailure::of(df_account_app::wire::ErrorCode::NotFound)
            }),
        )
        .merge(admin_routes::<S, M, P>())
        .merge(campaign_routes::<S, M, P>())
        .merge(session_routes::<S, M, P>())
        .merge(join_and_display_routes::<S, M, P>());
    // The acknowledgement exists only for a placement that waits for it (a preview's); on any
    // other the path is an unknown one.
    let routes = if state.ports.placement().observes_display() {
        routes.route(
            "/app/api/sessions/{session_id}/seen",
            post(table::table_seen::<S, M, P>),
        )
    } else {
        routes
    };
    // The local outbox verification lookup is only mounted when the server explicitly attached a
    // development outbox; in demo and production it falls through to `/app/api/{*missing}` (404).
    let routes = if state.dev_outbox.is_some() {
        routes.route(
            "/app/api/dev/verify-link",
            post(auth::dev_verify_link::<S, M, P>),
        )
    } else {
        routes
    };
    routes
        .layer(DefaultBodyLimit::max(MAXIMUM_BODY_BYTES))
        .layer(middleware::from_fn(api_headers))
        .layer(middleware::from_fn(crate::log::request_logging))
        .with_state(state)
}

/// The API under `/app/api/` and the bundle in `bundle_directory` under `/app/`.
pub fn router<S: AccountStore, M: EmailSender, P: Ports>(
    state: AppApiState<S, M, P>,
    bundle_directory: impl Into<PathBuf>,
) -> Router {
    crate::log::startup_app_api(
        state.origin.as_str(),
        state.table_origin.is_configured(),
        session::live_session_available(&state),
        !state.dev_sign_in.is_empty(),
    );
    api_router(state).merge(router_for_bundle(bundle_directory))
}
