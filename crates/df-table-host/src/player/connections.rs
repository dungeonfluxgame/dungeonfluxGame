//! The player listener's accept loop, which owns every connection it accepts.
//!
//! `axum::serve` spawns its connection tasks out of sight, so a connection that never finishes
//! (a long poll, a half-sent request, a stalled handler) could outlive the shutdown deadline.
//! Here each accepted connection is a task in one `JoinSet`: a graceful stop ends the accept loop
//! and lets the connections finish, and the cut signal aborts whatever is left, whatever it is
//! waiting for.

use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
mod stall;

use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

/// How long a peer may hold a connection without moving it on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Timeouts {
    /// Longest the head of a request may take to arrive.
    pub(super) header: Duration,
    /// Longest an answer may sit unwritten because the peer does not read it.
    pub(super) write_stall: Duration,
}

/// How the player listener is told to stop: first gracefully, then by cutting what is left.
#[derive(Debug, Clone)]
pub struct StopSignals {
    /// Set to stop accepting and let the requests in flight finish.
    pub graceful: watch::Receiver<bool>,
    /// Set to abort every open connection.
    pub cut: watch::Receiver<bool>,
}

impl StopSignals {
    /// Signals that never fire: their senders are gone, which means "no one will stop this".
    pub fn never() -> Self {
        let (_, graceful) = watch::channel(false);
        let (_, cut) = watch::channel(false);
        Self { graceful, cut }
    }
}

/// Completes when `signal` is set. A signal whose sender is gone never completes.
pub(super) async fn is_set(mut signal: watch::Receiver<bool>) {
    if signal.wait_for(|set| *set).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Whether accepting failed because of the one connection (it went away before it was taken), so
/// the listener goes on.
fn is_connection_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

/// Serves `routes` on `listener` until `stop.graceful` is set, then until the open connections
/// finish, or until `stop.cut` is set, which aborts them. Each request carries the address of its
/// connection as `ConnectInfo<SocketAddr>`. At most `limit` connections are open at once: a
/// connection past it is not accepted until one ends. A connection that ends is reaped at once,
/// so what the listener holds is bounded by `limit` for as long as it runs; `observe` is told how
/// many connection tasks are held after each accepted connection. A connection that takes longer
/// than `timeouts.header` to send the head of a request is closed, so one that never finishes its
/// headers frees its slot; so is one that stops reading an answer for `timeouts.write_stall`
/// (HTTP/1 only, with a timer: without one hyper's header deadline is off).
/// It returns when no connection task is left. When accepting fails (other than for the one
/// connection) the open connections are aborted at once and the error is returned.
pub(super) async fn serve(
    listener: TcpListener,
    routes: Router,
    stop: StopSignals,
    limit: usize,
    timeouts: Timeouts,
    observe: impl Fn(usize),
) -> io::Result<()> {
    let mut connections = JoinSet::new();
    let room = Arc::new(Semaphore::new(limit));
    let mut stopping = pin!(is_set(stop.graceful.clone()));
    let accepting = loop {
        // A finished connection is reaped before the next is accepted.
        while connections.try_join_next().is_some() {}
        let permit = tokio::select! {
            () = &mut stopping => break Ok(()),
            // A connection may end while the listener waits for room: it is reaped as it does.
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            permit = Arc::clone(&room).acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => break Err(io::Error::from(io::ErrorKind::Other)),
            },
        };
        // A task whose connection ended gave its permit back just before it ended: it is reaped
        // before another is accepted, so the tasks held never pass `limit`.
        while connections.len() >= limit && connections.join_next().await.is_some() {}
        tokio::select! {
            () = &mut stopping => break Ok(()),
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, address)) => {
                    let service = TowerToHyperService::new(
                        routes.clone().layer(axum::Extension(ConnectInfo(address))),
                    );
                    let graceful = stop.graceful.clone();
                    connections.spawn(async move {
                        // Auto-detection waits for a protocol prefix before the header timer
                        // starts. Use HTTP/1 directly, retaining WebSocket upgrades.
                        let served = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(timeouts.header)
                            .serve_connection(
                                TokioIo::new(stall::StallGuard::new(stream, timeouts.write_stall)),
                                service,
                            )
                            .with_upgrades();
                        let mut served = pin!(served);
                        tokio::select! {
                            _ = &mut served => {}
                            () = is_set(graceful) => {
                                served.as_mut().graceful_shutdown();
                                let _ = served.await;
                            }
                        }
                        drop(permit);
                    });
                    observe(connections.len());
                }
                Err(error) if is_connection_error(&error) => {}
                Err(error) => break Err(error),
            },
        }
    };
    drop(listener);
    // A listener that failed accepts nothing more: the host is ending, so what is open is cut at
    // once and the failure is returned now, never after an open long poll ends.
    if accepting.is_ok() {
        tokio::select! {
            () = async { while connections.join_next().await.is_some() {} } => {}
            () = is_set(stop.cut) => {}
        }
    }
    // What is still open when the cut comes ends here, whatever it is waiting for.
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    accepting
}

#[cfg(test)]
mod connections_tests;
