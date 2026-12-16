//! Bounded regular-file I/O, atomic save/delete/rewind persistence, summary caching, and JSON
//! sidecar helpers for saved adventures.

use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use df_playground::seat::wire::SavedAdventureSummary;

use crate::atomic_file::write_atomically;
use crate::io_cause::IoCause;
use crate::seat::request::SeatError;
use crate::state::AppState;

use super::types::SAVES_DIRECTORY;
use super::{
    MAXIMUM_REWIND_STEPS, MAXIMUM_SAVED_ADVENTURES, RewindPoint, RewindTarget,
    SAVED_ADVENTURE_SCHEMA, SavedAdventure,
};

/// Hard upper bound on bytes read from a single saved-adventure JSON file (`16 MiB`).
const MAX_SAVE_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(unix)]
const O_NOFOLLOW: i32 = {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64"),
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "arm", target_arch = "aarch64")),
    ))]
    {
        0o400_000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android",
    )))]
    {
        0
    }
};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_symlink_or_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        metadata.file_type().is_symlink()
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_lowercase().as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn read_bounded_regular_bytes(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let link_meta = std::fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&link_meta) || !link_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save path is not a regular file",
        ));
    }
    if link_meta.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save file exceeded maximum size",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if O_NOFOLLOW != 0 {
            options.custom_flags(O_NOFOLLOW);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let opened_meta = file.metadata()?;
    if is_symlink_or_reparse(&opened_meta) || !opened_meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save path is not a regular file",
        ));
    }
    if opened_meta.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save file exceeded maximum size",
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save file exceeded maximum size",
        ));
    }
    Ok(bytes)
}

/// Whether `id` is a safe save identifier (`[a-z0-9_-]{1,64}` and never a Windows reserved DOS
/// device name).
pub(crate) fn is_valid_save_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
        && !is_windows_reserved_device_name(id)
}

/// Generates a fresh save id from the host's wall clock.
pub(crate) fn new_save_id(now_ms: u64) -> String {
    format!("save-{now_ms}")
}

/// Directory where saved adventures are stored for `app`.
pub(crate) fn saves_directory(app: &AppState) -> PathBuf {
    app.seats().directory().parent().map_or_else(
        || app.seats().directory().join(SAVES_DIRECTORY),
        |root| root.join(SAVES_DIRECTORY),
    )
}

fn save_file_name(id: &str) -> String {
    format!("{id}.json")
}

fn history_directory(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}-history"))
}

fn step_file_name(step: u64) -> String {
    format!("step-{step:06}.json")
}

fn parse_step_file_name(name: &str) -> Option<u64> {
    name.strip_prefix("step-")?
        .strip_suffix(".json")?
        .parse()
        .ok()
}

/// Reads one saved adventure by `id` from `directory`.
pub(crate) fn read_save(directory: &Path, id: &str) -> Result<SavedAdventure, SeatError> {
    read_save_with_limit(directory, id, MAX_SAVE_FILE_BYTES)
}

pub(super) fn read_save_with_limit(
    directory: &Path,
    id: &str,
    max_bytes: u64,
) -> Result<SavedAdventure, SeatError> {
    if !is_valid_save_id(id) {
        return Err(SeatError::NothingToContinue);
    }
    let path = directory.join(save_file_name(id));
    let bytes = read_bounded_regular_bytes(&path, max_bytes).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            SeatError::NothingToContinue
        } else {
            SeatError::Storage {
                cause: IoCause::from_kind(error.kind()),
            }
        }
    })?;
    let save: SavedAdventure = serde_json::from_slice(&bytes).map_err(|_| SeatError::Storage {
        cause: IoCause::InvalidData,
    })?;
    if save.schema != SAVED_ADVENTURE_SCHEMA {
        return Err(SeatError::Storage {
            cause: IoCause::InvalidData,
        });
    }
    Ok(save)
}

/// Writes `save` atomically into `directory`, records a per-turn rewind snapshot under
/// `<id>-history/step-<NNNNNN>.json`, and prunes oldest saves/snapshots beyond their bounds.
pub(crate) fn write_save(directory: &Path, save: &SavedAdventure) -> Result<(), SeatError> {
    if !is_valid_save_id(&save.id) {
        return Err(SeatError::Storage {
            cause: IoCause::InvalidData,
        });
    }
    let bytes = serde_json::to_vec_pretty(save).map_err(|_| SeatError::Storage {
        cause: IoCause::InvalidData,
    })?;
    write_atomically(directory, &save_file_name(&save.id), &bytes).map_err(|error| {
        SeatError::Storage {
            cause: IoCause::from_kind(error.kind()),
        }
    })?;
    let hist = history_directory(directory, &save.id);
    let _ = write_atomically(&hist, &step_file_name(save.runner.step), &bytes);
    prune_history(&hist);
    invalidate_summary_cache(directory);
    prune_oldest(directory);
    Ok(())
}

/// Deletes the saved adventure `id` and its rewind history from `directory`; returns whether the
/// save file was removed.
pub(crate) fn delete_save(directory: &Path, id: &str) -> Result<bool, SeatError> {
    if !is_valid_save_id(id) {
        return Err(SeatError::NothingToContinue);
    }
    let path = directory.join(save_file_name(id));
    let _ = std::fs::remove_dir_all(history_directory(directory, id));
    let result = match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(SeatError::Storage {
            cause: IoCause::from_kind(error.kind()),
        }),
    };
    invalidate_summary_cache(directory);
    result
}

/// Lists all rewind snapshots kept for `id`, oldest step first.
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, reason = "dev-only rewind")
)]
pub(crate) fn list_rewind_points(
    directory: &Path,
    id: &str,
) -> Result<Vec<RewindPoint>, SeatError> {
    if !is_valid_save_id(id) {
        return Err(SeatError::NothingToContinue);
    }
    let hist = history_directory(directory, id);
    let Ok(entries) = std::fs::read_dir(&hist) else {
        return Ok(Vec::new());
    };
    let mut points: Vec<RewindPoint> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let _ = parse_step_file_name(name)?;
            let bytes = read_bounded_regular_bytes(&entry.path(), MAX_SAVE_FILE_BYTES).ok()?;
            let save: SavedAdventure = serde_json::from_slice(&bytes).ok()?;
            (save.schema == SAVED_ADVENTURE_SCHEMA).then_some(RewindPoint {
                step: save.runner.step,
                saved_at_ms: save.saved_at_ms,
                scene_index: save.scene_index,
                scene_count: save.scene_count,
                place_id: save.place_id,
                clues_found: save.clues_found,
                lines_heard: save.transcript.len(),
            })
        })
        .collect();
    points.sort_by_key(|point| point.step);
    Ok(points)
}

/// Rewinds saved adventure `id` to `target` (`StepsBack(n)` or exact `Step(s)`), promotes that
/// snapshot to `<id>.json`, removes snapshots newer than the target step, and returns the
/// restored [`SavedAdventure`].
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, reason = "dev-only rewind")
)]
pub(crate) fn rewind_save(
    directory: &Path,
    id: &str,
    target: RewindTarget,
) -> Result<SavedAdventure, SeatError> {
    let points = list_rewind_points(directory, id)?;
    if points.is_empty() {
        return Err(SeatError::NothingToContinue);
    }
    let chosen_step = match target {
        RewindTarget::Step(step) => points
            .iter()
            .find(|point| point.step == step)
            .map(|point| point.step)
            .ok_or(SeatError::NothingToContinue)?,
        RewindTarget::StepsBack(back) => {
            let idx = points.len().saturating_sub(1).saturating_sub(back);
            points[idx].step
        }
    };
    let hist = history_directory(directory, id);
    let bytes =
        read_bounded_regular_bytes(&hist.join(step_file_name(chosen_step)), MAX_SAVE_FILE_BYTES)
            .map_err(|error| SeatError::Storage {
                cause: IoCause::from_kind(error.kind()),
            })?;
    let save: SavedAdventure = serde_json::from_slice(&bytes).map_err(|_| SeatError::Storage {
        cause: IoCause::InvalidData,
    })?;
    write_atomically(directory, &save_file_name(id), &bytes).map_err(|error| {
        SeatError::Storage {
            cause: IoCause::from_kind(error.kind()),
        }
    })?;
    for point in points.iter().filter(|point| point.step > chosen_step) {
        let _ = std::fs::remove_file(hist.join(step_file_name(point.step)));
    }
    invalidate_summary_cache(directory);
    Ok(save)
}

fn prune_history(hist: &Path) {
    let Ok(entries) = std::fs::read_dir(hist) else {
        return;
    };
    let mut steps: Vec<u64> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().and_then(parse_step_file_name))
        .collect();
    if steps.len() <= MAXIMUM_REWIND_STEPS {
        return;
    }
    steps.sort_unstable();
    let drop_count = steps.len() - MAXIMUM_REWIND_STEPS;
    for old_step in &steps[..drop_count] {
        let _ = std::fs::remove_file(hist.join(step_file_name(*old_step)));
    }
}

const MAX_SUMMARY_CACHE_DIRS: usize = 32;

struct CachedSaveSummaries {
    dir_mtime: Option<std::time::SystemTime>,
    summaries: Vec<SavedAdventureSummary>,
}

static SUMMARY_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, CachedSaveSummaries>>,
> = std::sync::OnceLock::new();

fn invalidate_summary_cache(directory: &Path) {
    if let Some(cache) = SUMMARY_CACHE.get() {
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(directory);
    }
}

/// Lists summaries of all valid saved adventures in `directory`, newest first.
///
/// Results are cached per `directory` and validated against the directory's modification time
/// (as well as explicitly invalidated on every save, rewind, delete, and prune) so repeated
/// host `SeatView` builds avoid re-reading and parsing every save file on disk.
pub(crate) fn list_summaries(directory: &Path) -> Vec<SavedAdventureSummary> {
    let dir_mtime = std::fs::metadata(directory)
        .and_then(|meta| meta.modified())
        .ok();
    let cache =
        SUMMARY_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if dir_mtime.is_some() {
        let guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.get(directory)
            && entry.dir_mtime == dir_mtime
        {
            return entry.summaries.clone();
        }
    }
    let saves = list_summaries_uncached(directory);
    if dir_mtime.is_some() {
        let mut guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() >= MAX_SUMMARY_CACHE_DIRS && !guard.contains_key(directory) {
            guard.clear();
        }
        guard.insert(
            directory.to_path_buf(),
            CachedSaveSummaries {
                dir_mtime,
                summaries: saves.clone(),
            },
        );
    }
    saves
}

#[derive(serde::Deserialize)]
struct SavedHeroHeader {
    name: String,
}

/// Lightweight header carrying only the fields needed for [`SavedAdventureSummary`] so listing
/// saves skips parsing multi-MB full stories, transcripts, and world snapshots.
#[derive(serde::Deserialize)]
struct SavedAdventureHeader {
    schema: u32,
    id: String,
    saved_at_ms: u64,
    title: String,
    #[serde(default)]
    hook: String,
    scene_index: usize,
    scene_count: usize,
    #[serde(default)]
    place_label: String,
    clues_found: usize,
    #[serde(default)]
    party: Vec<SavedHeroHeader>,
}

impl SavedAdventureHeader {
    fn summary(self) -> SavedAdventureSummary {
        SavedAdventureSummary {
            id: self.id,
            title: self.title,
            hook: self.hook,
            scene_index: self.scene_index,
            scene_count: self.scene_count,
            place_label: self.place_label,
            clues_found: self.clues_found,
            saved_at_ms: self.saved_at_ms,
            party_names: self.party.into_iter().map(|hero| hero.name).collect(),
        }
    }
}

fn list_summaries_uncached(directory: &Path) -> Vec<SavedAdventureSummary> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut saves: Vec<SavedAdventureSummary> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if name.starts_with('.') || !name.ends_with(".json") {
                return None;
            }
            let bytes = read_bounded_regular_bytes(&entry.path(), MAX_SAVE_FILE_BYTES).ok()?;
            if let Ok(header) = serde_json::from_slice::<SavedAdventureHeader>(&bytes) {
                return (header.schema == SAVED_ADVENTURE_SCHEMA).then(|| header.summary());
            }
            let save: SavedAdventure = serde_json::from_slice(&bytes).ok()?;
            (save.schema == SAVED_ADVENTURE_SCHEMA).then(|| save.summary())
        })
        .collect();
    saves.sort_by(|left, right| {
        right
            .saved_at_ms
            .cmp(&left.saved_at_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    saves
}

fn prune_oldest(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let json_count = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| !name.starts_with('.') && name.ends_with(".json"))
        })
        .count();
    if json_count <= MAXIMUM_SAVED_ADVENTURES {
        return;
    }
    let summaries = list_summaries_uncached(directory);
    if summaries.len() <= MAXIMUM_SAVED_ADVENTURES {
        return;
    }
    for stale in &summaries[MAXIMUM_SAVED_ADVENTURES..] {
        let _ = std::fs::remove_file(directory.join(save_file_name(&stale.id)));
        let _ = std::fs::remove_dir_all(history_directory(directory, &stale.id));
    }
    invalidate_summary_cache(directory);
}

pub(super) fn read_optional_json_sidecar(
    directory: &Path,
    file_name: &str,
) -> Result<Option<serde_json::Value>, SeatError> {
    let path = directory.join(file_name);
    let bytes = match read_bounded_regular_bytes(&path, MAX_SAVE_FILE_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SeatError::Storage {
                cause: IoCause::from_kind(error.kind()),
            });
        }
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| SeatError::Storage {
            cause: IoCause::InvalidData,
        })?;
    Ok(Some(value))
}

pub(super) fn write_optional_json_sidecar(
    directory: &Path,
    file_name: &str,
    value: Option<&serde_json::Value>,
) -> Result<(), SeatError> {
    let Some(value) = value else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| SeatError::Storage {
        cause: IoCause::InvalidData,
    })?;
    write_atomically(directory, file_name, &bytes).map_err(|error| SeatError::Storage {
        cause: IoCause::from_kind(error.kind()),
    })
}
