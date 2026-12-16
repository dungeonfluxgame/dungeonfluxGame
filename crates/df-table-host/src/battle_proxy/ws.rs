//! WebSocket upgrade tunnel and live revocation loop for `/battle/grpc`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::battle_session::BATTLE_SEAT_GRANT_HEADER;
use crate::state::AppState;

use super::auth::{authorize_battle_ws, watch_battle_ws_revocation, ws_origin_allowed_for};
use super::http::read_response_head;
use super::{
    PROXY_TIMEOUT, append_forwarded_headers, bad_gateway_response, gateway_timeout_response,
    inactive_battle_response, resolve_upstream_addr, rewrite_target,
};

const WS_SEAT_GRANT_TTL_MS: u64 = 2 * 60 * 60 * 1_000;
const BATTLE_WS_MAX_LIFETIME: Duration = Duration::from_millis(WS_SEAT_GRANT_TTL_MS);
const BATTLE_WS_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub(super) fn build_upstream_ws_head(
    target: &str,
    addr: &str,
    headers: &HeaderMap,
    seat_grant: Option<&str>,
) -> String {
    let mut req_head =
        format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n");
    append_forwarded_headers(
        &mut req_head,
        headers,
        &[
            header::CONNECTION,
            header::UPGRADE,
            header::SEC_WEBSOCKET_KEY,
            header::SEC_WEBSOCKET_VERSION,
            header::SEC_WEBSOCKET_PROTOCOL,
            header::SEC_WEBSOCKET_EXTENSIONS,
        ],
        seat_grant,
    );
    req_head
}

async fn copy_bidirectional_with_idle<A, B>(a: &mut A, b: &mut B, idle_timeout: Duration)
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut a_buf = [0_u8; 8192];
    let mut b_buf = [0_u8; 8192];
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            () = &mut idle => break,
            res = a.read(&mut a_buf) => match res {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                    if !matches!(
                        tokio::time::timeout(PROXY_TIMEOUT, b.write_all(&a_buf[..n])).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
            },
            res = b.read(&mut b_buf) => match res {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                    if !matches!(
                        tokio::time::timeout(PROXY_TIMEOUT, a.write_all(&b_buf[..n])).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
            },
        }
    }
    let _ = a.shutdown().await;
    let _ = b.shutdown().await;
}

pub(super) async fn proxy_grpc_websocket(
    State(state): State<Arc<AppState>>,
    mut request: Request,
) -> Response {
    let peer_ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    // Strip any client-supplied battle seat grant header before further processing.
    request.headers_mut().remove(BATTLE_SEAT_GRANT_HEADER);
    if !ws_origin_allowed_for(request.headers(), state.audience_is_https(), peer_ip) {
        state
            .record_line("BATTLE proxy_refused route=grpc cause=cross_origin_websocket".to_owned());
        return (
            StatusCode::FORBIDDEN,
            "cross-origin websocket upgrade refused",
        )
            .into_response();
    }
    // Require valid seat key or display token BEFORE acquiring any tunnel concurrency slot.
    let (ws_auth, (grant_seat, grant_role), principal_key) =
        match authorize_battle_ws(&state, request.headers(), peer_ip).await {
            Ok(authorized) => authorized,
            Err(response) => {
                state.record_line(
                    "BATTLE proxy_refused route=grpc cause=unauthenticated".to_owned(),
                );
                return *response;
            }
        };
    let Some(principal_guard) = state
        .battle_ws_principal_limiter()
        .try_acquire(principal_key)
    else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many active battle websocket streams for this client",
        )
            .into_response();
    };
    let Ok(permit) = Arc::clone(state.battle_ws_permits()).try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many active battle websocket streams",
        )
            .into_response();
    };
    let addr = match resolve_upstream_addr(&state, "grpc") {
        Ok(addr) => addr,
        Err(response) => return response,
    };
    let target = rewrite_target(request.uri().path(), request.uri().query(), false);

    let grant_level = match &ws_auth {
        super::auth::BattleWsAuth::Display { level }
        | super::auth::BattleWsAuth::Seat { level, .. } => level.as_str(),
    };
    let Some(seat_grant) = state
        .battle_session()
        .mint_seat_grant(grant_seat, &grant_role, WS_SEAT_GRANT_TTL_MS)
        .or_else(|| {
            state.battle_session().mint_seat_grant_for_level(
                grant_seat,
                &grant_role,
                grant_level,
                WS_SEAT_GRANT_TTL_MS,
            )
        })
    else {
        return inactive_battle_response();
    };

    let mut upstream = match tokio::time::timeout(PROXY_TIMEOUT, TcpStream::connect(&addr)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            state.record_line(format!(
                "BATTLE proxy_error route=grpc addr={addr} cause=unreachable detail={error}"
            ));
            return bad_gateway_response();
        }
        Err(_) => {
            state.record_line(format!(
                "BATTLE proxy_error route=grpc addr={addr} cause=connect_timeout"
            ));
            return gateway_timeout_response();
        }
    };

    let req_head = build_upstream_ws_head(&target, &addr, request.headers(), Some(&seat_grant));

    if let Err(error) = upstream.write_all(req_head.as_bytes()).await {
        state.record_line(format!(
            "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_write detail={error}"
        ));
        return bad_gateway_response();
    }

    let (status, resp_headers, leftover) =
        match tokio::time::timeout(PROXY_TIMEOUT, read_response_head(&mut upstream)).await {
            Ok(Ok(parsed)) => parsed,
            Ok(Err(message)) => {
                state.record_line(format!(
                    "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_read detail={message}"
                ));
                return bad_gateway_response();
            }
            Err(_) => {
                state.record_line(format!(
                    "BATTLE proxy_error route=grpc addr={addr} cause=upgrade_timeout"
                ));
                return gateway_timeout_response();
            }
        };

    if status != StatusCode::SWITCHING_PROTOCOLS {
        let mut response = Response::builder().status(status);
        for (name, value) in &resp_headers {
            response = response.header(name, value);
        }
        return response
            .body(Body::from(leftover))
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }

    let changes_rx = state.watch_changes();
    let state_for_task = Arc::clone(&state);
    let on_upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let _permit = permit;
        let _principal_guard = principal_guard;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let mut client = TokioIo::new(upgraded);
        if !leftover.is_empty() && client.write_all(&leftover).await.is_err() {
            return;
        }
        tokio::select! {
            () = copy_bidirectional_with_idle(
                &mut client,
                &mut upstream,
                BATTLE_WS_IDLE_TIMEOUT,
            ) => {}
            () = tokio::time::sleep(BATTLE_WS_MAX_LIFETIME) => {}
            () = watch_battle_ws_revocation(state_for_task, ws_auth, changes_rx) => {}
        }
        let _ = client.shutdown().await;
        let _ = upstream.shutdown().await;
    });

    let mut builder = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for (name, value) in &resp_headers {
        builder = builder.header(name, value);
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}
