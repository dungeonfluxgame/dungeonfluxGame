//! `df-battle serve`: loads the catalog, stages the fights and serves the routes on loopback until
//! Ctrl-C.
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use crate::catalog::{CatalogError, LevelCatalog};
use crate::options::ServeOptions;
use crate::roster::default_roster;
use crate::routes::{BattleHost, router};
use crate::srd::{SrdLoadError, install_srd};

/// Why the host could not serve.
#[derive(Debug)]
pub enum ServeError {
    Srd(SrdLoadError),
    Catalog(CatalogError),
    /// The port could not be bound or the server failed.
    Listen(std::io::Error),
    /// Staging the levels stopped before it finished.
    Staging,
}

impl fmt::Display for ServeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Srd(error) => write!(formatter, "{error}"),
            Self::Catalog(error) => write!(formatter, "{error}"),
            Self::Listen(error) => write!(formatter, "cannot serve: {error}"),
            Self::Staging => formatter.write_str("staging the levels stopped"),
        }
    }
}

impl std::error::Error for ServeError {}

/// Serves until Ctrl-C.
pub async fn run_serve(options: ServeOptions) -> Result<(), ServeError> {
    install_srd(&options.srd_manifest).map_err(ServeError::Srd)?;
    let ServeOptions {
        port,
        levels_directory,
        package_directory,
        seed,
        ..
    } = options;
    let host = tokio::task::spawn_blocking(move || {
        let catalog = LevelCatalog::load(&levels_directory)?;
        Ok(BattleHost::stage(
            catalog,
            &default_roster(),
            seed,
            package_directory,
        ))
    })
    .await
    .map_err(|_| ServeError::Staging)?
    .map_err(ServeError::Catalog)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(ServeError::Listen)?;
    df_observe::record_audit_line(
        "BATTLE",
        format!(
            "BATTLE serve port={port} levels={} seed={seed}",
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
