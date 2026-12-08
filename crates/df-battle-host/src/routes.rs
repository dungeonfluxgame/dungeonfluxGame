//! The battle dev host's routes (`df_battlefield::wire::path`) and the state they read.
use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use df_battlefield::wire::{BattleView, path};

use crate::battle::{StagedBattle, stage};
use crate::catalog::{CatalogLevel, FileError, LevelCatalog};
use crate::floor::FloorGrid;
use crate::limits::MAXIMUM_LEVEL_FILE_BYTES;
use crate::roster::Member;

/// The page's file in the package directory.
const PAGE_FILE: &str = "index.html";
/// A level's collision voxel files, beside its manifest.
const VOXEL_METADATA_FILE: &str = "scene.voxel.json";
const VOXEL_TREE_FILE: &str = "scene.voxel.bin";

/// What the routes serve: the catalog, the fight staged on each level and the page's package.
#[derive(Debug)]
pub struct BattleHost {
    catalog: LevelCatalog,
    battles: BTreeMap<String, StagedBattle>,
    package_directory: PathBuf,
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

impl BattleHost {
    /// Lays a grid on every served level's floor and stages `roster` on it with dice seeded by
    /// `seed`. A level whose fight cannot be staged is still served, without a fight.
    pub fn stage(
        catalog: LevelCatalog,
        roster: &[Member],
        seed: u64,
        package_directory: PathBuf,
    ) -> Self {
        for skipped in catalog.skipped() {
            record(format!(
                "BATTLE level skipped id={} reason={}",
                skipped.id,
                skipped.cause.key()
            ));
        }
        let mut battles = BTreeMap::new();
        for level in catalog.levels() {
            let id = &level.entry.id;
            let Some(floor) = floor_of(&catalog, level) else {
                continue;
            };
            let (cols, rows) = floor.dimensions();
            match stage(&floor, roster, seed) {
                Ok(battle) => {
                    record(format!(
                        "BATTLE level loaded id={id} splats={} open={} blocked={} grid={} cols={cols} \
rows={rows} combatants={}",
                        level.entry.splats,
                        floor.open_count(),
                        floor.blocked_count(),
                        floor.source().key(),
                        battle.battle().combatants().len()
                    ));
                    battles.insert(id.clone(), battle);
                }
                Err(error) => record(format!(
                    "BATTLE level unstaged id={id} splats={} open={} blocked={} reason={} cause={error:?}",
                    level.entry.splats,
                    floor.open_count(),
                    floor.blocked_count(),
                    error.key()
                )),
            }
        }
        Self {
            catalog,
            battles,
            package_directory,
        }
    }

    pub fn catalog(&self) -> &LevelCatalog {
        &self.catalog
    }

    /// The fight staged on `level`, as the page draws it.
    pub fn battle_view(&self, level: &str) -> Option<BattleView> {
        self.battles.get(level).map(|battle| battle.view(level))
    }
}

/// The level's grid: its voxels' largest open floor, or a flat grid over its bounds when it has no
/// voxel files or they are refused (logged). `None` (logged) when neither can be laid.
fn floor_of(catalog: &LevelCatalog, level: &CatalogLevel) -> Option<FloorGrid> {
    let id = &level.entry.id;
    let read = |file: &str| {
        catalog
            .file_path(id, file)
            .ok()
            .and_then(|path| std::fs::read(path).ok())
    };
    if let (Some(json), Some(bin)) = (read(VOXEL_METADATA_FILE), read(VOXEL_TREE_FILE)) {
        match FloorGrid::from_voxels(&json, &bin) {
            Ok(floor) => return Some(floor),
            Err(error) => record(format!(
                "BATTLE grid_fallback id={id} reason={}",
                error.key()
            )),
        }
    }
    match FloorGrid::flat(level.facts.bounds_min_m, level.facts.bounds_max_m) {
        Ok(floor) => Some(floor),
        Err(error) => {
            record(format!(
                "BATTLE level unstaged id={id} reason={}",
                error.key()
            ));
            None
        }
    }
}

/// The router over `host`.
pub fn router(host: Arc<BattleHost>) -> Router {
    Router::new()
        .route(path::PAGE, get(page))
        .route(path::PACKAGE_FILE, get(package_file))
        .route(path::LEVELS, get(levels))
        .route(path::LEVEL_FILE, get(level_file))
        .route(path::STATE, get(battle_state))
        .with_state(host)
}

/// Why a file could not be sent.
enum SendError {
    Missing,
    TooLarge,
}

fn read_bounded(path: &FilePath) -> Result<Vec<u8>, SendError> {
    let length = std::fs::metadata(path)
        .map_err(|_| SendError::Missing)?
        .len();
    if length > MAXIMUM_LEVEL_FILE_BYTES {
        return Err(SendError::TooLarge);
    }
    std::fs::read(path).map_err(|_| SendError::Missing)
}

fn content_type(file: &str) -> &'static str {
    match file.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Sends the file at `path` (named `file` for its type); `fresh` asks the browser not to cache it.
async fn send_file(path: PathBuf, file: &str, fresh: bool) -> Response {
    let read = tokio::task::spawn_blocking(move || read_bounded(&path)).await;
    match read {
        Ok(Ok(bytes)) => {
            let mut response =
                ([(header::CONTENT_TYPE, content_type(file))], bytes).into_response();
            if fresh {
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            }
            response
        }
        Ok(Err(SendError::Missing)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(SendError::TooLarge)) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn page(State(host): State<Arc<BattleHost>>) -> Response {
    send_file(host.package_directory.join(PAGE_FILE), PAGE_FILE, true).await
}

async fn package_file(State(host): State<Arc<BattleHost>>, Path(file): Path<String>) -> Response {
    let valid = !file.starts_with('.')
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let path = host.package_directory.join(&file);
    send_file(path, &file, true).await
}

async fn levels(State(host): State<Arc<BattleHost>>) -> Response {
    Json(host.catalog.list()).into_response()
}

async fn level_file(
    State(host): State<Arc<BattleHost>>,
    Path((level, file)): Path<(String, String)>,
) -> Response {
    match host.catalog.file_path(&level, &file) {
        Ok(path) => send_file(path, &file, false).await,
        Err(error) => {
            let reason = match error {
                FileError::UnknownLevel => "unknown_level",
                FileError::InvalidPath => "invalid_path",
            };
            record(format!("BATTLE file_refused level={level} reason={reason}"));
            match error {
                FileError::UnknownLevel => StatusCode::NOT_FOUND.into_response(),
                FileError::InvalidPath => StatusCode::BAD_REQUEST.into_response(),
            }
        }
    }
}

async fn battle_state(State(host): State<Arc<BattleHost>>, Path(level): Path<String>) -> Response {
    let Some(view) = host.battle_view(&level) else {
        record(format!(
            "BATTLE state_refused level={level} reason=no_battle"
        ));
        return StatusCode::NOT_FOUND.into_response();
    };
    record(format!(
        "BATTLE state served level={level} round={} active={} combatants={} cols={} rows={}",
        view.round,
        view.active
            .map_or_else(|| "none".to_owned(), |id| id.to_string()),
        view.combatants.len(),
        view.grid.cols,
        view.grid.rows
    ));
    Json(view).into_response()
}
