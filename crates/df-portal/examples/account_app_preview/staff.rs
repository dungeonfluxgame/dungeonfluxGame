//! `GET /preview/staff-code?email=` (the account preview only, loopback only, only with
//! `DF_PREVIEW_PLACEMENT`): the code a seeded staff member's authenticator shows now, so the staff
//! second step and set-up can be tried without a phone (`planning/staff-access.md` section 10).

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Json, Router,
    extract::{ConnectInfo, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;

use df_customer::{AccountStore, EmailAddress, fakes::MemoryAccountStore};
use df_portal::app_api::fakes::FakePorts;

#[derive(Clone)]
pub struct StaffCodes {
    pub ports: Arc<FakePorts>,
    pub accounts: MemoryAccountStore,
    pub is_enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    email: String,
}

pub fn router(codes: StaffCodes) -> Router {
    Router::new()
        .route("/preview/staff-code", get(code))
        .with_state(codes)
}

async fn code(
    State(codes): State<StaffCodes>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(asked): Query<Asked>,
) -> Response {
    if !peer.ip().is_loopback() || !codes.is_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(email) = EmailAddress::parse(&asked.email) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(Some(account)) = codes.accounts.account_by_email(email.normalized()).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match codes.ports.operators.preview_code(account.id).await {
        Ok(Some(code)) => Json(json!({ "code": code })).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
