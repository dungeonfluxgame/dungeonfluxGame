//! `df-battle serve`, the development host: loads the catalog, lays each level's grid and serves
//! the play and dev routes on loopback until Ctrl-C, with open seats (any phone plays any hero).
//! Battles start when the page first asks for a level's state.
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::catalog::{CatalogError, LevelCatalog};
use crate::finisher::{self, settings::FinisherSetup};
use crate::hand::seats::{BATTLE_SEAT_SECRET_ENV, HeroSeats, OpenSeats, SignedBattleSeats};
use crate::narration::{self, DEFAULT_CACHE_DIRECTORY, Narration};
use crate::options::ServeOptions;
use crate::party::{PartyError, hero_names, read_party};
use crate::routes::{BattleHost, BattleSettings, dev_router, play_router};
use crate::tempo::compose::{self, DEFAULT_COMPOSED_DIRECTORY, MusicComposer};

/// Maximum concurrent open HTTP/WebSocket TCP connections accepted by `df-battle serve`.
pub const MAX_CONCURRENT_CONNECTIONS: usize = 256;
/// Maximum time allowed for a new TCP connection to finish sending its initial HTTP header block.
pub const HTTP_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Explicit opt-in environment variable (`=1`) required to bind non-loopback in dev mode.
pub const ALLOW_UNSAFE_DEV_BIND_ENV: &str = "DF_ALLOW_UNSAFE_DEV_BIND";

/// Refuses non-loopback binds in development mode unless `DF_ALLOW_UNSAFE_DEV_BIND=1` is set.
pub(crate) fn check_dev_bind(
    production: bool,
    bind: IpAddr,
    allow_unsafe_env: Option<&str>,
) -> Result<(), ServeError> {
    if !production && !bind.is_loopback() {
        let allowed = allow_unsafe_env.is_some_and(|value| value.trim() == "1");
        if !allowed {
            return Err(ServeError::UnsafeDevBind(bind));
        }
    }
    Ok(())
}

/// Selects the seat-authorization policy: production mode or any configured
/// [`BATTLE_SEAT_SECRET_ENV`] enforces [`SignedBattleSeats`] (failing closed if invalid/missing);
/// local development without a secret retains [`OpenSeats`].
pub(crate) fn select_seats(production: bool, secret_env: Option<&str>) -> Arc<dyn HeroSeats> {
    let has_env = secret_env.is_some_and(|value| !value.trim().is_empty());
    if production || has_env {
        Arc::new(SignedBattleSeats::new(secret_env))
    } else {
        Arc::new(OpenSeats)
    }
}

/// Advances a `\r\n\r\n` header-end detector across `bytes`, returning `true` once seen.
fn advance_header_end(state: &mut u8, bytes: &[u8]) -> bool {
    for &byte in bytes {
        *state = match (*state, byte) {
            (0, b'\r') => 1,
            (1, b'\n') => 2,
            (1, b'\r') => 1,
            (2, b'\r') => 3,
            (3, b'\n') => return true,
            (3, b'\r') => 1,
            _ => 0,
        };
    }
    false
}

/// TCP stream holding an owned concurrency permit released automatically on drop, with a bounded
/// deadline to finish delivering the initial HTTP header block (Slowloris protection).
pub(crate) struct PermittedStream {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
    header_deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    header_end_state: u8,
}

impl AsyncRead for PermittedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                if self.header_deadline.is_some() {
                    let after = buf.filled().len();
                    if after > before {
                        let mut state = self.header_end_state;
                        let finished = advance_header_end(&mut state, &buf.filled()[before..after]);
                        self.header_end_state = state;
                        if finished {
                            self.header_deadline = None;
                        } else if let Some(deadline) = self.header_deadline.as_mut()
                            && deadline.as_mut().poll(cx).is_ready()
                        {
                            return Poll::Ready(Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "HTTP header read timeout",
                            )));
                        }
                    }
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => {
                if let Some(deadline) = self.header_deadline.as_mut()
                    && deadline.as_mut().poll(cx).is_ready()
                {
                    return Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "HTTP header read timeout",
                    )));
                }
                Poll::Pending
            }
        }
    }
}

impl AsyncWrite for PermittedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// `TcpListener` wrapper capping the number of live concurrent TCP connections and enforcing an
/// HTTP header read timeout on each accepted stream.
pub(crate) struct BoundedTcpListener {
    inner: TcpListener,
    permits: Arc<Semaphore>,
    header_timeout: Duration,
}

impl BoundedTcpListener {
    pub(crate) fn new(inner: TcpListener, max_connections: usize) -> Self {
        Self::with_header_timeout(inner, max_connections, HTTP_HEADER_READ_TIMEOUT)
    }

    pub(crate) fn with_header_timeout(
        inner: TcpListener,
        max_connections: usize,
        header_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            permits: Arc::new(Semaphore::new(max_connections.max(1))),
            header_timeout,
        }
    }
}

impl axum::serve::Listener for BoundedTcpListener {
    type Io = PermittedStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .expect("connection semaphore is never closed");
        let (stream, addr) = axum::serve::Listener::accept(&mut self.inner).await;
        let _ = stream.set_nodelay(true);
        (
            PermittedStream {
                inner: stream,
                _permit: permit,
                header_deadline: Some(Box::pin(tokio::time::sleep(self.header_timeout))),
                header_end_state: 0,
            },
            addr,
        )
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// Why the host could not serve.
#[derive(Debug)]
pub enum ServeError {
    Catalog(CatalogError),
    /// The port could not be bound or the server failed.
    Listen(std::io::Error),
    /// Laying the levels' grids stopped before it finished.
    Loading,
    Party(PartyError),
    /// Development mode refused to bind a non-loopback interface without explicit opt-in.
    UnsafeDevBind(IpAddr),
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Listen(error) => write!(formatter, "cannot serve: {error}"),
            Self::Loading => formatter.write_str("loading the levels stopped"),
            Self::Party(error) => write!(formatter, "{error}"),
            Self::UnsafeDevBind(bind) => write!(
                formatter,
                "refusing non-loopback dev bind {bind}; pass --prod or set \
                 {ALLOW_UNSAFE_DEV_BIND_ENV}=1"
            ),
        }
    }
}

impl std::error::Error for ServeError {}

/// Logs the heroes read from the party's sheets.
pub fn log_party(heroes: &[serde_json::Value]) {
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE party loaded heroes={} names={}",
            heroes.len(),
            hero_names(heroes).join(",")
        ),
    );
}

/// Every route of the development host: the play routes and the dev controls.
pub fn dev_server_router(host: Arc<BattleHost>) -> axum::Router {
    play_router(Arc::clone(&host)).merge(dev_router(host))
}

/// Production-safe routes only: play routes, gRPC stream, and health/readiness probes (no
/// `/dev/battle/*` and no `/mcp`).
pub fn prod_server_router(host: Arc<BattleHost>) -> axum::Router {
    play_router(host)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

/// Serves until Ctrl-C or SIGTERM.
pub async fn run_serve(options: ServeOptions) -> Result<(), ServeError> {
    let ServeOptions {
        bind,
        port,
        levels_directory,
        package_directory,
        assets_directory,
        seed,
        tick_ms,
        party,
        replays_directory,
        preset,
        production,
    } = options;
    let allow_unsafe = std::env::var(ALLOW_UNSAFE_DEV_BIND_ENV).ok();
    check_dev_bind(production, bind, allow_unsafe.as_deref())?;
    let heroes = match &party {
        Some(path) => read_party(path).map_err(ServeError::Party)?,
        None => Vec::new(),
    };
    if party.is_some() {
        log_party(&heroes);
    }
    // New battle music under its budget (`tempo::compose`); off with DF_BATTLE_MUSIC_COMPOSE=off.
    compose::install(Arc::new(MusicComposer::from_environment(PathBuf::from(
        DEFAULT_COMPOSED_DIRECTORY,
    ))));
    // The DM narrates aloud (`narration`); on with DF_BATTLE_NARRATION=on.
    if let Some(narrator) =
        Narration::from_environment(&assets_directory, PathBuf::from(DEFAULT_CACHE_DIRECTORY))
    {
        narration::install(Arc::new(narrator));
    }
    // The feature events the effect library has a look for, read again when it is saved.
    crate::vfx::install(&assets_directory);
    let settings = BattleSettings {
        assets_directory,
        seed,
        tick: Duration::from_millis(u64::from(tick_ms)),
        preset,
        party,
        replays_directory: replays_directory.clone(),
    };
    // Finishing-move clips: off unless DF_BATTLE_FINISHER says fake or fal (`finisher::settings`).
    let finisher = finisher::start(
        FinisherSetup::read(|name| std::env::var(name).ok().filter(|value| !value.is_empty())),
        &settings.assets_directory,
    )
    .await;
    let seat_secret = std::env::var(BATTLE_SEAT_SECRET_ENV).ok();
    let seats = select_seats(production, seat_secret.as_deref());
    let host = tokio::task::spawn_blocking(move || {
        let catalog = LevelCatalog::load(&levels_directory).map_err(ServeError::Catalog)?;
        Ok(
            BattleHost::new(catalog, settings, package_directory, heroes, seats)
                .with_finisher(finisher),
        )
    })
    .await
    .map_err(|_| ServeError::Loading)??;
    let address = SocketAddr::new(bind, port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(ServeError::Listen)?;
    let listener = BoundedTcpListener::new(listener, MAX_CONCURRENT_CONNECTIONS);
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE serve port={port} mode={} levels={} seed={seed} tick_ms={tick_ms} replays={:?}",
            if production { "prod" } else { "dev" },
            host.catalog().levels().len(),
            replays_directory.display().to_string()
        ),
    );
    let router = if production {
        prod_server_router(Arc::new(host))
    } else {
        dev_server_router(Arc::new(host))
    };
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(ServeError::Listen)?;
    df_observe::record_audit_line("BATTLE", "BATTLE stopped".to_owned());
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};
    use df_battle_hand::wire::HandError;

    use super::*;
    use crate::hand::seats::{BATTLE_SEAT_GRANT_HEADER, sign_battle_seat_grant};

    #[tokio::test]
    async fn select_seats_enforces_signed_fail_closed_in_prod_and_when_secret_set() {
        let headers = HeaderMap::new();

        // Production without secret fails closed.
        let prod_no_secret = select_seats(true, None);
        assert_eq!(
            prod_no_secret.check(&headers, "lvl", "hero").await,
            Err(HandError::NotYourHero)
        );

        // Dev without secret keeps OpenSeats.
        let dev_open = select_seats(false, None);
        assert_eq!(dev_open.check(&headers, "lvl", "hero").await, Ok(()));

        // Dev with secret configured enforces SignedBattleSeats.
        let secret = "0123456789abcdef-seat-secret";
        let dev_signed = select_seats(false, Some(secret));
        assert_eq!(
            dev_signed.check(&headers, "lvl", "hero").await,
            Err(HandError::NotYourHero)
        );
        let grant = sign_battle_seat_grant(secret, 1, "hero", u64::MAX).expect("grant");
        let mut authed = HeaderMap::new();
        authed.insert(
            BATTLE_SEAT_GRANT_HEADER,
            HeaderValue::from_str(&grant).expect("header"),
        );
        assert_eq!(dev_signed.check(&authed, "lvl", "hero").await, Ok(()));
    }

    #[test]
    fn check_dev_bind_blocks_non_loopback_dev_unless_explicitly_opted_in() {
        let loopback: IpAddr = "127.0.0.1".parse().expect("ip");
        let any_v4: IpAddr = "0.0.0.0".parse().expect("ip");
        let any_v6: IpAddr = "::".parse().expect("ip");

        assert!(check_dev_bind(false, loopback, None).is_ok());
        assert!(check_dev_bind(true, any_v4, None).is_ok());
        assert!(check_dev_bind(true, any_v6, None).is_ok());

        assert!(matches!(
            check_dev_bind(false, any_v4, None),
            Err(ServeError::UnsafeDevBind(ip)) if ip == any_v4
        ));
        assert!(matches!(
            check_dev_bind(false, any_v6, Some("0")),
            Err(ServeError::UnsafeDevBind(ip)) if ip == any_v6
        ));
        assert!(check_dev_bind(false, any_v4, Some("1")).is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bounded_listener_enforces_http_header_read_timeout_and_releases_slot() {
        use axum::routing::get;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let raw = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = raw.local_addr().expect("addr");
        let listener = BoundedTcpListener::with_header_timeout(raw, 1, Duration::from_millis(80));
        let router = axum::Router::new().route("/ping", get(|| async { "pong" }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // Slowloris client sends partial HTTP headers without `\r\n\r\n` and stalls.
        let mut slow = TcpStream::connect(address).await.expect("connect");
        slow.write_all(b"GET /ping HTTP/1.1\r\nHost: loc")
            .await
            .expect("write partial");
        let mut buf = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_secs(2), slow.read(&mut buf))
            .await
            .expect("header timeout closes connection promptly");
        assert!(
            matches!(read, Ok(0) | Err(_)),
            "stalled header connection must be dropped: {read:?}"
        );
        drop(slow);

        // The single connection permit is freed, so a normal HTTP request succeeds.
        let mut fast = TcpStream::connect(address).await.expect("connect fast");
        fast.write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write fast");
        let mut resp = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), fast.read_to_end(&mut resp))
            .await
            .expect("fast response arrives")
            .expect("read fast");
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains("200 OK"), "unexpected response: {text}");
        assert!(text.ends_with("pong"), "unexpected body: {text}");
        server.abort();
    }
}
