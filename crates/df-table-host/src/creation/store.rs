//! The creation machine's saved record: the whole `CreationTable` in `players/creation.json`,
//! beside the players books, so the phone's listener and the loopback listener (each with its own
//! routes) read one table, and a build survives a restart.
//!
//! A step reads the record, changes it and writes it back whole under one lock, on the blocking
//! pool. No record is no creation yet.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use df_table::creation::CreationTable;

use super::request::CreationRouteError;
use super::rules::HeroRules;
use crate::blocking::{WriteLock, run_blocking};
use crate::io_cause::IoCause;
use crate::state::AppState;

const CREATION_FILE: &str = "creation.json";
const MAX_CACHE_DIRS: usize = 32;

/// Held around each read-change-write of the record, so two steps never overwrite each other.
static RECORD_LOCK: WriteLock = WriteLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn file_stamp(path: &Path) -> Result<Option<FileStamp>, ErrorKind> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(FileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        })),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.kind()),
    }
}

struct CachedCreation {
    stamp: FileStamp,
    catalog: String,
    table: CreationTable,
}

struct CachedHeroes {
    stamp: FileStamp,
    heroes: HeroStates,
}

static CREATION_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedCreation>>> = OnceLock::new();
static HEROES_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedHeroes>>> = OnceLock::new();

fn creation_cache() -> &'static Mutex<HashMap<PathBuf, CachedCreation>> {
    CREATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn heroes_cache() -> &'static Mutex<HashMap<PathBuf, CachedHeroes>> {
    HEROES_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_creation(directory: &Path, catalog: String, table: CreationTable) {
    let Ok(Some(stamp)) = file_stamp(&directory.join(CREATION_FILE)) else {
        creation_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(directory);
        return;
    };
    let mut cache = creation_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= MAX_CACHE_DIRS && !cache.contains_key(directory) {
        cache.clear();
    }
    cache.insert(
        directory.to_path_buf(),
        CachedCreation {
            stamp,
            catalog,
            table,
        },
    );
}

fn cache_heroes(directory: &Path, heroes: HeroStates) {
    let Ok(Some(stamp)) = file_stamp(&directory.join(HEROES_FILE)) else {
        heroes_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(directory);
        return;
    };
    let mut cache = heroes_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= MAX_CACHE_DIRS && !cache.contains_key(directory) {
        cache.clear();
    }
    cache.insert(directory.to_path_buf(), CachedHeroes { stamp, heroes });
}

fn storage(kind: ErrorKind) -> CreationRouteError {
    CreationRouteError::Storage {
        cause: IoCause::from_kind(kind),
    }
}

/// The folder the record is kept in.
pub(super) fn directory(app: &AppState) -> PathBuf {
    app.players_dir().to_path_buf()
}

/// The catalog a saved record was derived under is not the one the process runs: its builds were
/// derived again, and those that no longer stand went back to drafting.
struct CatalogChanged {
    /// The record the change was found in (its folder), so two records with one pair log each.
    record: String,
    from: Option<String>,
    to: String,
    moved_back: usize,
}

/// The catalog changes written to the log (each from-to pair once per process), so a change is
/// written once however often the record is read before a step saves it.
static LOGGED: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

impl CatalogChanged {
    /// The log line, or none when this very change was already written.
    fn line_once(&self) -> Option<String> {
        let key = format!("{}|{:?}>{}", self.record, self.from, self.to);
        let mut logged = LOGGED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A bounded memory: past a few records the oldest entries are forgotten.
        if logged.len() >= 64 {
            logged.clear();
        }
        logged.insert(key).then(|| self.line())
    }

    fn line(&self) -> String {
        format!(
            "CREATION catalog_changed from={} to={} moved_back={}",
            self.from.as_deref().unwrap_or("unrecorded"),
            self.to,
            self.moved_back
        )
    }
}

fn read(
    directory: &Path,
) -> Result<(Option<CreationTable>, Option<CatalogChanged>), CreationRouteError> {
    let path = directory.join(CREATION_FILE);
    let now = df_rules::srd::ruleset().identity().to_string();
    let stamp = match file_stamp(&path) {
        Ok(Some(stamp)) => stamp,
        Ok(None) => {
            creation_cache()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(directory);
            return Ok((None, None));
        }
        Err(kind) => return Err(storage(kind)),
    };
    {
        let cache = creation_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = cache.get(directory)
            && entry.stamp == stamp
            && entry.catalog == now
        {
            return Ok((Some(entry.table.clone()), None));
        }
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((None, None)),
        Err(error) => return Err(storage(error.kind())),
    };
    let mut table: CreationTable =
        serde_json::from_slice(&bytes).map_err(|_| storage(ErrorKind::InvalidData))?;
    // A record made under another catalog is pinned to it: once play started its heroes are not
    // derived again under rules they were not built by, so it is refused. A table still gathering
    // is migrated explicitly: its builds are derived again, those that no longer stand go back
    // to drafting, and the change is logged.
    let changed = if table.catalog() == Some(now.as_str()) {
        None
    } else if table.is_started() {
        // Started under another catalog, or under one never recorded (a record from before
        // identities): refused, never relabeled with this process's.
        return Err(CreationRouteError::CatalogChanged {
            saved: table.catalog().unwrap_or("unrecorded").to_owned(),
            running: now,
        });
    } else {
        // Migrated explicitly: derived again, and Ready only by being submitted again, so the
        // equipment is given again under the new catalog.
        let moved_back = table.revalidate(&HeroRules) + table.unready_all();
        Some(CatalogChanged {
            record: directory.display().to_string(),
            from: table.catalog().map(str::to_owned),
            to: now.clone(),
            moved_back,
        })
    };
    // The reconciliation of the lobby's flags is recorded in the record itself, so it survives a
    // restart: set here with the migration, cleared only when every flag is taken back.
    if changed.is_some() {
        table.mark_lobby_pending();
    }
    table.set_catalog(now.clone());
    if changed.is_none() {
        cache_creation(directory, now, table.clone());
    }
    Ok((Some(table), changed))
}

fn write(directory: &Path, table: &CreationTable) -> Result<(), CreationRouteError> {
    let bytes = serde_json::to_vec_pretty(table).map_err(|_| storage(ErrorKind::InvalidData))?;
    crate::atomic_file::write_atomically(directory, CREATION_FILE, &bytes)
        .map_err(|error| storage(error.kind()))?;
    if let Some(catalog) = table.catalog() {
        cache_creation(directory, catalog.to_owned(), table.clone());
    } else {
        creation_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(directory);
    }
    Ok(())
}

/// The record as it stands; none when creation has not begun.
pub(super) async fn load(app: &AppState) -> Result<Option<CreationTable>, CreationRouteError> {
    let directory = directory(app);
    let (table, changed) = run_blocking(
        move || {
            let _held = RECORD_LOCK.lock();
            read(&directory)
        },
        CreationRouteError::Stopped,
    )
    .await?;
    if let Some(line) = changed.and_then(|changed| changed.line_once()) {
        app.record_line(line);
    }
    Ok(table)
}

/// Reads the record, lets `change` change it (a table is made for a record not there yet when
/// `change` asks for one) and writes it back when `change` succeeds; answers what `change`
/// answered.
pub(super) async fn change<T: Send + 'static>(
    app: &AppState,
    change: impl FnOnce(Option<CreationTable>) -> Result<(CreationTable, T), CreationRouteError>
    + Send
    + 'static,
) -> Result<T, CreationRouteError> {
    let directory = directory(app);
    let (answer, changed) = run_blocking(
        move || {
            let _held = RECORD_LOCK.lock();
            let (table, changed) = read(&directory)?;
            let (mut table, answer) = change(table)?;
            // Every saved record names the catalog its builds were derived under: a table read
            // here already carries it, a table a step makes afresh gets it now.
            if table.catalog().is_none() {
                table.set_catalog(df_rules::srd::ruleset().identity().to_string());
            }
            write(&directory, &table)?;
            Ok((answer, changed))
        },
        CreationRouteError::Stopped,
    )
    .await?;
    if let Some(line) = changed.and_then(|changed| changed.line_once()) {
        app.record_line(line);
    }
    Ok(answer)
}

/// Each built hero's live state between sessions, by hero id: its vitals, and whether its starting
/// equipment went into its inventory.
pub(super) type HeroStates = std::collections::BTreeMap<u64, HeroState>;

/// One hero's live state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HeroState {
    pub(super) vitals: df_rules::hero::HeroVitals,
    /// The starting equipment is in the hero's inventory (given once).
    #[serde(default)]
    pub(super) kit_given: bool,
    /// Which starting equipment was given (its items and gold): a build whose kit changed is
    /// given the new one, not told its old kit is still there.
    #[serde(default)]
    pub(super) kit_key: Option<String>,
    /// A hand-out of the starting equipment has begun and not ended: the bag holds part of it over
    /// an empty bag, so a retry may empty it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) kit_pending: bool,
    /// The hero's bag as the last hand-out left it (its held items): a bag still exactly that
    /// holds nothing but the kit, so a changed kit may replace it. A bag that differs holds the
    /// hero's own things, which a hand-out never takes away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) kit_bag: Option<Vec<crate::world::InventoryItem>>,
}

const HEROES_FILE: &str = "hero-states.json";

fn read_heroes(directory: &Path) -> Result<HeroStates, CreationRouteError> {
    let path = directory.join(HEROES_FILE);
    let stamp = match file_stamp(&path) {
        Ok(Some(stamp)) => stamp,
        Ok(None) => {
            heroes_cache()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(directory);
            return Ok(HeroStates::new());
        }
        Err(kind) => return Err(storage(kind)),
    };
    {
        let cache = heroes_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = cache.get(directory)
            && entry.stamp == stamp
        {
            return Ok(entry.heroes.clone());
        }
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(HeroStates::new()),
        Err(error) => return Err(storage(error.kind())),
    };
    let heroes: HeroStates =
        serde_json::from_slice(&bytes).map_err(|_| storage(ErrorKind::InvalidData))?;
    cache_heroes(directory, heroes.clone());
    Ok(heroes)
}

/// Reads both `creation.json` and `hero-states.json` under one lock acquisition (hitting the
/// mtime/len-validated in-memory cache when unchanged).
pub(super) async fn load_both(
    app: &AppState,
) -> Result<(Option<CreationTable>, HeroStates), CreationRouteError> {
    let directory = directory(app);
    let (table, changed, heroes) = run_blocking(
        move || {
            let _held = RECORD_LOCK.lock();
            let (table, changed) = read(&directory)?;
            let heroes = read_heroes(&directory)?;
            Ok((table, changed, heroes))
        },
        CreationRouteError::Stopped,
    )
    .await?;
    if let Some(line) = changed.and_then(|changed| changed.line_once()) {
        app.record_line(line);
    }
    Ok((table, heroes))
}

/// Synchronously reads `hero-states.json` for `app` under `RECORD_LOCK`; returns an empty map when
/// the file does not exist yet.
pub(super) fn load_heroes_sync(app: &AppState) -> Result<HeroStates, CreationRouteError> {
    let dir = directory(app);
    let _held = RECORD_LOCK.lock();
    read_heroes(&dir)
}

/// Every built hero's live state; none recorded yet is an empty record.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn load_heroes(app: &AppState) -> Result<HeroStates, CreationRouteError> {
    let directory = directory(app);
    run_blocking(
        move || {
            let _held = RECORD_LOCK.lock();
            read_heroes(&directory)
        },
        CreationRouteError::Stopped,
    )
    .await
}

/// Reads the heroes' live state and the creation record, lets `change` change the live state and
/// writes it back when `change` succeeds; answers what `change` answered.
pub(super) async fn change_heroes<T: Send + 'static>(
    app: &AppState,
    change: impl FnOnce(&mut HeroStates, Option<&CreationTable>) -> Result<T, CreationRouteError>
    + Send
    + 'static,
) -> Result<T, CreationRouteError> {
    let directory = directory(app);
    run_blocking(
        move || {
            let _held = RECORD_LOCK.lock();
            let (table, _) = read(&directory)?;
            let mut heroes = read_heroes(&directory)?;
            let answer = change(&mut heroes, table.as_ref())?;
            let bytes =
                serde_json::to_vec_pretty(&heroes).map_err(|_| storage(ErrorKind::InvalidData))?;
            crate::atomic_file::write_atomically(&directory, HEROES_FILE, &bytes)
                .map_err(|error| storage(error.kind()))?;
            cache_heroes(&directory, heroes);
            Ok(answer)
        },
        CreationRouteError::Stopped,
    )
    .await
}
