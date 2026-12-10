//! `df-battle serve`, the development host: loads the catalog, lays each level's grid and serves
//! the play and dev routes on loopback until Ctrl-C, with open seats (any phone plays any hero).
//! Battles start when the page first asks for a level's state.
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::catalog::{CatalogError, LevelCatalog};
use crate::finisher::{self, settings::FinisherSetup};
use crate::hand::seats::OpenSeats;
use crate::narration::{self, DEFAULT_CACHE_DIRECTORY, Narration};
use crate::options::ServeOptions;
use crate::party::{PartyError, hero_names, read_party};
use crate::routes::{BattleHost, BattleSettings, dev_router, play_router};
use crate::tempo::compose::{self, DEFAULT_COMPOSED_DIRECTORY, MusicComposer};

/// Why the host could not serve.
#[derive(Debug)]
pub enum ServeError {
    Catalog(CatalogError),
    /// The port could not be bound or the server failed.
    Listen(std::io::Error),
    /// Laying the levels' grids stopped before it finished.
    Loading,
    Party(PartyError),
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Listen(error) => write!(formatter, "cannot serve: {error}"),
            Self::Loading => formatter.write_str("loading the levels stopped"),
            Self::Party(error) => write!(formatter, "{error}"),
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
    let host = tokio::task::spawn_blocking(move || {
        let catalog = LevelCatalog::load(&levels_directory).map_err(ServeError::Catalog)?;
        Ok(BattleHost::new(
            catalog,
            settings,
            package_directory,
            heroes,
            Arc::new(OpenSeats),
        )
        .with_finisher(finisher))
    })
    .await
    .map_err(|_| ServeError::Loading)??;
    let address = SocketAddr::new(bind, port);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(ServeError::Listen)?;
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
