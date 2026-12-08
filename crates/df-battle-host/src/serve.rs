//! `df-battle serve`: loads the catalog, lays each level's grid and serves the routes on loopback
//! until Ctrl-C. Battles start when the page first asks for a level's state.
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use crate::catalog::{CatalogError, LevelCatalog};
use crate::options::ServeOptions;
use crate::routes::{BattleHost, BattleSettings, router};

/// Why the host could not serve.
#[derive(Debug)]
pub enum ServeError {
    Catalog(CatalogError),
    /// The port could not be bound or the server failed.
    Listen(std::io::Error),
    /// Laying the levels' grids stopped before it finished.
    Loading,
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Listen(error) => write!(formatter, "cannot serve: {error}"),
            Self::Loading => formatter.write_str("loading the levels stopped"),
        }
    }
}

impl std::error::Error for ServeError {}

/// Serves until Ctrl-C.
pub async fn run_serve(options: ServeOptions) -> Result<(), ServeError> {
    let ServeOptions {
        port,
        levels_directory,
        package_directory,
        assets_directory,
        seed,
        tick_ms,
    } = options;
    let settings = BattleSettings {
        assets_directory,
        seed,
        tick: Duration::from_millis(u64::from(tick_ms)),
    };
    let host = tokio::task::spawn_blocking(move || {
        let catalog = LevelCatalog::load(&levels_directory)?;
        Ok(BattleHost::new(catalog, settings, package_directory))
    })
    .await
    .map_err(|_| ServeError::Loading)?
    .map_err(ServeError::Catalog)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(ServeError::Listen)?;
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE serve port={port} levels={} seed={seed} tick_ms={tick_ms}",
            host.catalog().levels().len()
        ),
    );
    axum::serve(listener, router(Arc::new(host)))
        .with_graceful_shutdown(async {
            // A failed signal registration ends the wait at once, which stops the host.
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(ServeError::Listen)?;
    df_observe::record_audit_line("BATTLE", "BATTLE stopped".to_owned());
    Ok(())
}
