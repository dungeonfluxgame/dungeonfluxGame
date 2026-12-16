//! Shared Session Compute Authorization routes (`PLAY_SEAT_POOL`, `PLAY_SEAT_POOL_CONTRIBUTE`).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use df_playground::seat::wire::{PoolContributeRequest, SessionPoolView};

use super::helpers::{answer_phone, authenticated_seat};
use crate::dev_http::read_body;
use crate::seat::book::SeatRecord;
use crate::seat::request::SeatError;
use crate::state::AppState;

fn payer_id_for(record: &SeatRecord) -> String {
    record
        .account_id
        .clone()
        .unwrap_or_else(|| format!("seat-{}", record.seat))
}

fn pool_view_for(snapshot: &crate::spend::SessionPoolSnapshot, payer_id: &str) -> SessionPoolView {
    // Privacy guardrail: never expose other players' raw account_ids or individual contribution
    // amounts to other seats by default.
    SessionPoolView {
        balance_micro_usd: snapshot.pool_balance_micro_usd,
        total_contributed_micro_usd: snapshot.total_contributed_micro_usd,
        total_billed_micro_usd: snapshot.total_billed_micro_usd,
        profit_margin_bps: snapshot.profit_margin_bps,
        enforced: snapshot.enforced,
        your_account_balance_micro_usd: snapshot.account_balances.get(payer_id).copied(),
        your_contributed_micro_usd: snapshot.contributions.get(payer_id).copied().unwrap_or(0),
        contributors: Vec::new(),
    }
}

/// `GET PLAY_SEAT_POOL`: returns the shared session pool status for any seated player (host or
/// non-host).
pub(super) async fn seat_pool(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let payer_id = payer_id_for(&record);
        let snapshot = state.spend().snapshot();
        Ok::<_, SeatError>(pool_view_for(&snapshot, &payer_id))
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_SEAT_POOL_CONTRIBUTE`: lets any seated player (host or non-host) contribute funds
/// from their player account balance into the shared session pool.
pub(super) async fn seat_pool_contribute(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let mut conflict_error: Option<(&'static str, String)> = None;
    let result = async {
        let record = authenticated_seat(&state, &headers).await?;
        let PoolContributeRequest {
            amount_cents,
            operation_id,
        } = read_body(bytes)?;
        let payer_id = payer_id_for(&record);
        let require_backed = state.spend().enforced() || cfg!(not(feature = "dev-surfaces"));
        if require_backed
            && record.account_id.is_none()
            && state.spend().account_balance(&payer_id).is_none()
        {
            state.record_line(format!(
                "SEAT pool_contribute_refused seat={} payer={payer_id} \
                 amount_cents={amount_cents} reason=unbacked_guest",
                record.seat
            ));
            return Err(SeatError::NotApplied);
        }
        let snapshot = match state.spend().contribute_idempotent(
            &payer_id,
            amount_cents,
            operation_id.as_deref(),
        ) {
            Ok(snapshot) => snapshot,
            Err(error @ crate::spend::PoolContributeError::IdempotencyConflict { .. }) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                conflict_error = Some(("idempotency_conflict", error.to_string()));
                return Err(SeatError::NotApplied);
            }
            Err(
                error @ crate::spend::PoolContributeError::InsufficientAccountBalance {
                    available_micro_usd,
                    ..
                },
            ) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                let cents = available_micro_usd / df_commerce::margin::MICRO_USD_PER_CENT;
                let dollars = cents / 100;
                let rem_cents = cents % 100;
                conflict_error = Some((
                    "insufficient_account_balance",
                    format!(
                        "Insufficient account credit (${dollars}.{rem_cents:02} available) — \
                         add credit on your dashboard."
                    ),
                ));
                return Err(SeatError::NotApplied);
            }
            Err(error @ crate::spend::PoolContributeError::BalanceCapExceeded { .. }) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                conflict_error = Some(("balance_cap_exceeded", error.to_string()));
                return Err(SeatError::NotApplied);
            }
            Err(error) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                return Err(SeatError::NotApplied);
            }
        };
        state.record_line_and_echo(format!(
            "SEAT pool_contributed seat={} payer={payer_id} amount_cents={amount_cents} \
             pool_balance_micro_usd={}",
            record.seat, snapshot.pool_balance_micro_usd
        ));
        Ok::<_, SeatError>(pool_view_for(&snapshot, &payer_id))
    }
    .await;
    if let Some((code, message)) = conflict_error {
        return IntoResponse::into_response((
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "outcome": "rejected",
                "error": {
                    "error": code,
                    "message": message,
                },
                "message": message,
            })),
        ));
    }
    answer_phone(&state, result)
}
