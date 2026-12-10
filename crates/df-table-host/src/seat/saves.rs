//! Durable saved adventures (`saves/<id>.json` beside the players book): pausing, auto-saving,
//! listing, deleting and resuming a story with its complete state and history intact.
//!
//! One [`SavedAdventure`] captures the full [`Story`] (including clues found, examined items,
//! DM narration, struck/served places, revealable secrets, current play phase and companions),
//! the phone Story tab's transcript ([`SavedLine`]), the runner's turn/history state
//! ([`RunnerResumeState`]), the party roster ([`SavedHero`]), and a complete snapshot of the
//! campaign's [`WorldDocument`](crate::world::document::WorldDocument) (persona emotions,
//! relationships, known names, inventories, memory books, quests and visited places).
//!
//! Every write goes through [`crate::atomic_file::write_atomically`] and prunes oldest saves
//! beyond [`MAXIMUM_SAVED_ADVENTURES`]. Audit lines:
//! `SEAT adventure_saved id=.. scene=.. clues=.. lines=..`,
//! `SEAT adventure_resumed id=.. scene=.. clues=.. lines=..`,
//! `SEAT adventure_deleted id=..`.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use df_playground::seat::wire::SavedAdventureSummary;
use df_table::ports::Clock;

use super::request::SeatError;
use super::talk::SavedLine;
use crate::atomic_file::write_atomically;
use crate::blocking::run_blocking;
use crate::io_cause::IoCause;
use crate::observe::WallClock;
use crate::persona::story::{Story, read_story, story_path, write_story};
use crate::persona::story_way::PlayPhase;
use crate::state::AppState;
use crate::world::document::{SavedWorld, WorldDelta};

/// The version of the saved-adventure file format.
pub(crate) const SAVED_ADVENTURE_SCHEMA: u32 = 1;

/// Maximum number of saved adventures retained on disk; oldest saves beyond this bound are pruned.
pub(crate) const MAXIMUM_SAVED_ADVENTURES: usize = 32;

/// Maximum number of per-turn rewind snapshots kept per saved adventure for dev rewind.
pub(crate) const MAXIMUM_REWIND_STEPS: usize = 25;

/// Subdirectory beside `players/` where saved adventures live.
const SAVES_DIRECTORY: &str = "saves";

/// Summary of one historical turn snapshot available for dev rewind.
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, reason = "dev-only rewind")
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RewindPoint {
    pub(crate) step: u64,
    pub(crate) saved_at_ms: u64,
    pub(crate) scene_index: usize,
    pub(crate) scene_count: usize,
    pub(crate) place_id: String,
    pub(crate) clues_found: usize,
    pub(crate) lines_heard: usize,
}

/// How far back a dev rewind goes: a relative number of turns back, or an exact step number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindTarget {
    StepsBack(usize),
    Step(u64),
}

/// One hero of the saved party, including live stats/vitals, backstory & campaign enhancements,
/// build picks and media artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedHero {
    pub(crate) hero_id: u64,
    pub(crate) persona: String,
    pub(crate) name: String,
    pub(crate) species: String,
    pub(crate) class: String,
    #[serde(default)]
    pub(crate) look_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) portrait: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reference_sheet: Option<String>,
    /// Live HP, temp HP, Hit Point Dice, limited feature uses and spell slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vitals: Option<df_rules::hero::HeroVitals>,
    /// Live campaign backstory (including any enhancements made during play).
    #[serde(default)]
    pub(crate) backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical base backstory snapshot.
    #[serde(default)]
    pub(crate) base_backstory: df_playground::pages::creation::HeroBackstory,
    /// Canonical level-1 build picks.
    #[serde(default)]
    pub(crate) base_picks: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) hero_revision: u64,
}

/// One examined item or close-up visual artifact kept in the saved session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedArtifactRef {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evidence: Option<String>,
}

/// Historical visual and media artifacts produced or referenced during this adventure.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedArtifacts {
    /// Scene plates and way plates generated for this story and party.
    #[serde(default)]
    pub(crate) scene_plates: Vec<String>,
    /// Close-up pictures of examined items and evidence.
    #[serde(default)]
    pub(crate) item_closeups: Vec<SavedArtifactRef>,
    /// Painting / gallery sheet pictures kept in world memory.
    #[serde(default)]
    pub(crate) gallery_sheets: Vec<String>,
    /// Hero reference sheets and portraits by persona id.
    #[serde(default)]
    pub(crate) hero_sheets: BTreeMap<String, String>,
}

/// Cumulative session statistics tracked across pauses and resumes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionStats {
    #[serde(default)]
    pub(crate) started_at_ms: u64,
    #[serde(default)]
    pub(crate) elapsed_ms: u64,
    #[serde(default)]
    pub(crate) pause_count: u32,
    #[serde(default)]
    pub(crate) turns_played: u64,
    #[serde(default)]
    pub(crate) lines_heard: usize,
    #[serde(default)]
    pub(crate) clues_seen: usize,
    #[serde(default)]
    pub(crate) clues_worked_out: usize,
    #[serde(default)]
    pub(crate) places_visited: usize,
    #[serde(default)]
    pub(crate) dangers_faced: usize,
    #[serde(default)]
    pub(crate) items_examined: usize,
    #[serde(default)]
    pub(crate) companions_gained: usize,
}

/// The runner's in-flight flow state so `development/market-thread.sh` resumes at the exact turn
/// and with the full conversation history (`HISTORY`) intact.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunnerResumeState {
    #[serde(default)]
    pub(crate) history: Vec<String>,
    #[serde(default)]
    pub(crate) arrived: usize,
    #[serde(default)]
    pub(crate) step: u64,
    #[serde(default)]
    pub(crate) opening: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) story_struck: Option<String>,
    #[serde(default)]
    pub(crate) place_presence: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage_number: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stage_look: Option<String>,
}

/// Complete, self-contained snapshot of a story adventure in progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedAdventure {
    pub(crate) schema: u32,
    pub(crate) id: String,
    pub(crate) saved_at_ms: u64,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) hook: String,
    pub(crate) scene_index: usize,
    pub(crate) scene_count: usize,
    pub(crate) place_id: String,
    #[serde(default)]
    pub(crate) place_label: String,
    pub(crate) clues_found: usize,
    #[serde(default)]
    pub(crate) party: Vec<SavedHero>,
    pub(crate) story: Story,
    #[serde(default)]
    pub(crate) transcript: Vec<SavedLine>,
    #[serde(default)]
    pub(crate) runner: RunnerResumeState,
    #[serde(default)]
    pub(crate) world: SavedWorld,
    #[serde(default)]
    pub(crate) artifacts: SavedArtifacts,
    #[serde(default)]
    pub(crate) stats: SessionStats,
}

impl SavedAdventure {
    /// Compact summary sent to the host's phone for the Continue screen.
    pub(crate) fn summary(&self) -> SavedAdventureSummary {
        SavedAdventureSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            hook: self.hook.clone(),
            scene_index: self.scene_index,
            scene_count: self.scene_count,
            place_label: self.place_label.clone(),
            clues_found: self.clues_found,
            saved_at_ms: self.saved_at_ms,
            party_names: self.party.iter().map(|hero| hero.name.clone()).collect(),
        }
    }
}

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

fn read_save_with_limit(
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
            let idx = points.len().saturating_sub(1 + back);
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

/// Derives the current scene index (1-based), total scenes, place id and place label from `story`.
fn current_place_info(story: &Story) -> (usize, usize, String, String) {
    let scene_count = story.scenes.len();
    let place_id = match story.phase.as_ref() {
        Some(PlayPhase::Place { place }) => place.clone(),
        Some(PlayPhase::Way { from, .. }) => from.clone(),
        None => story
            .scenes
            .first()
            .map(|scene| scene.id.clone())
            .unwrap_or_default(),
    };
    let index = story
        .scenes
        .iter()
        .position(|scene| scene.id == place_id)
        .unwrap_or(0);
    let place_label = story
        .scenes
        .get(index)
        .map(|scene| scene.place.clone())
        .unwrap_or_default();
    (index + 1, scene_count, place_id, place_label)
}

/// Captures the live story, transcript, runner state, party (with live vitals, backstory
/// enhancements and media artifacts), world snapshot, historical artifacts and session statistics
/// into `saves/<id>.json`.
pub(crate) async fn capture_live(
    app: &Arc<AppState>,
    id: String,
    mut party: Vec<SavedHero>,
    runner: RunnerResumeState,
    is_pause: bool,
) -> Result<SavedAdventure, SeatError> {
    let story_file = story_path(app);
    let saves_dir = saves_directory(app);
    let transcript = app.seats().talk().snapshot_heard();
    let world = app.world_book().snapshot().to_saved();
    let saved_at_ms = WallClock.now_ms();

    // Enrich each party hero with live vitals (HP, spell slots, hit dice, feature uses) and live
    // HeroRecord data (backstory enhancements, base backstory, build picks, portrait/sheet).
    if let Ok(mut open) = app.seats().open().await {
        let books = open.books();
        for hero in &mut party {
            if let Some(record) = books.hero(hero.hero_id) {
                hero.portrait = record.portrait.clone();
                hero.backstory = record.backstory.clone();
                hero.base_backstory = record.base_backstory.clone();
                hero.base_picks = record.base_picks.clone();
                hero.hero_revision = record.revision;
            }
        }
    }
    for hero in &mut party {
        if let Ok(vitals) = crate::creation::hero_vitals(app, hero.hero_id).await {
            hero.vitals = vitals;
        }
    }

    let save = run_blocking(
        move || {
            let story = read_story(&story_file).map_err(|_| SeatError::NothingToContinue)?;
            let previous = read_save(&saves_dir, &id).ok();
            let (scene_index, scene_count, place_id, place_label) = current_place_info(&story);
            let clues_found = story.findings.seen.len();

            let story_heroes: Vec<super::story_scenario::StoryHero> = party
                .iter()
                .map(|hero| super::story_scenario::StoryHero {
                    persona: hero.persona.clone(),
                    name: hero.name.clone(),
                    look_key: hero.look_key.clone(),
                })
                .collect();
            let plates_prefix = super::story_scenario::plates_key(&story, &story_heroes);
            let mut scene_plates: Vec<String> = story
                .scenes
                .iter()
                .map(|scene| format!("{plates_prefix}-{}.png", scene.id))
                .collect();
            for way in &story.ways {
                scene_plates.push(format!("{plates_prefix}-{}-way.png", way.from));
            }
            let item_closeups: Vec<SavedArtifactRef> = story
                .items
                .iter()
                .map(|item| SavedArtifactRef {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    place: item.place.clone(),
                    picture: item.picture.clone(),
                    evidence: item.evidence.clone(),
                })
                .collect();
            let gallery_sheets: Vec<String> = world
                .galleries
                .values()
                .map(|sidecar| sidecar.picture.clone())
                .collect();
            let mut hero_sheets = BTreeMap::new();
            for hero in &party {
                if let Some(sheet) = hero.reference_sheet.as_ref().or(hero.portrait.as_ref()) {
                    hero_sheets.insert(hero.persona.clone(), sheet.clone());
                }
            }
            let artifacts = SavedArtifacts {
                scene_plates,
                item_closeups,
                gallery_sheets,
                hero_sheets,
            };

            let prev_stats = previous.as_ref().map(|prev| &prev.stats);
            let started_at_ms = prev_stats
                .map(|stats| stats.started_at_ms)
                .filter(|ms| *ms > 0)
                .unwrap_or(saved_at_ms);
            let prev_saved_at = previous
                .as_ref()
                .map_or(started_at_ms, |prev| prev.saved_at_ms);
            let prev_elapsed = prev_stats.map_or(0, |stats| stats.elapsed_ms);
            let elapsed_ms = prev_elapsed.saturating_add(saved_at_ms.saturating_sub(prev_saved_at));
            let pause_count = prev_stats
                .map_or(0, |stats| stats.pause_count)
                .saturating_add(u32::from(is_pause));
            let places_visited = story.served.len().max(scene_index);
            let stats = SessionStats {
                started_at_ms,
                elapsed_ms,
                pause_count,
                turns_played: runner.step,
                lines_heard: transcript.len(),
                clues_seen: story.findings.seen.len(),
                clues_worked_out: story.findings.worked_out.len(),
                places_visited,
                dangers_faced: story.struck.len(),
                items_examined: story
                    .items
                    .iter()
                    .filter(|item| item.picture.is_some())
                    .count(),
                companions_gained: story.company.companions.len(),
            };

            let save = SavedAdventure {
                schema: SAVED_ADVENTURE_SCHEMA,
                id,
                saved_at_ms,
                title: story.title.clone(),
                hook: story.hook.clone(),
                scene_index,
                scene_count,
                place_id,
                place_label,
                clues_found,
                party,
                story,
                transcript,
                runner,
                world,
                artifacts,
                stats,
            };
            write_save(&saves_dir, &save)?;
            Ok(save)
        },
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    app.record_line(format!(
        "SEAT adventure_saved id={} scene={}/{} place={} clues={}/{} lines={} history={} \
         items={} pauses={}",
        save.id,
        save.scene_index,
        save.scene_count,
        save.place_id,
        save.stats.clues_seen,
        save.stats.clues_worked_out,
        save.transcript.len(),
        save.runner.history.len(),
        save.stats.items_examined,
        save.stats.pause_count
    ));
    Ok(save)
}

/// Restores `save` into `story.json`, the campaign's `WorldBook`, hero vitals, hero backstory
/// enhancements, `SeatTalk::heard` for `seats`, and the TV's clues tray.
pub(crate) async fn restore_live(
    app: &Arc<AppState>,
    save: &SavedAdventure,
    seats: &[u64],
) -> Result<(), SeatError> {
    let story_file = story_path(app);
    let story = save.story.clone();
    run_blocking(
        move || {
            write_story(&story_file, &story).map_err(|_| SeatError::Storage {
                cause: IoCause::Other,
            })
        },
        SeatError::Storage {
            cause: IoCause::Other,
        },
    )
    .await?;
    let world = save.world.clone();
    let book = app.world_book().clone();
    let commit = run_blocking(
        move || book.commit(WorldDelta::restore_world(world)),
        crate::world::book::WorldCommitError::Unavailable,
    )
    .await;
    if let Err(error) = commit {
        app.record_line(format!(
            "SEAT adventure_resume_world_failed id={} error={}",
            save.id,
            error.key()
        ));
    }
    // Restore each party hero's live vitals and backstory enhancements.
    for hero in &save.party {
        if let Some(vitals) = hero.vitals.clone() {
            let _ = crate::creation::restore_vitals(app, hero.hero_id, vitals).await;
        }
    }
    if let Ok(mut open) = app.seats().open().await {
        let mut changed_heroes = false;
        for hero in &save.party {
            if !hero.backstory.is_empty()
                && open
                    .books()
                    .set_backstory(hero.hero_id, hero.backstory.clone())
                    .is_ok()
            {
                changed_heroes = true;
            }
        }
        if changed_heroes {
            let _ = open.save(super::book::Book::Heroes).await;
        }
    }
    let lines = app.seats().talk().restore_heard(seats, &save.transcript);
    let empty_found = crate::persona::story_clues::CluesFound {
        seen: Vec::new(),
        worked_out: Vec::new(),
        workable: Vec::new(),
        stalled: false,
    };
    let notes = crate::persona::story_clues::board(&save.story, &empty_found);
    if !notes.is_empty() {
        let _ = crate::playground::apply_scene_changes(
            app,
            vec![df_playground::scene::SceneChange::Clues { notes }],
        )
        .await;
    }
    crate::persona::story_mark::show_story_mark(app, &save.story).await;
    app.record_line(format!(
        "SEAT adventure_resumed id={} scene={}/{} place={} clues={}/{} lines={} history={} \
         items={} pauses={}",
        save.id,
        save.scene_index,
        save.scene_count,
        save.place_id,
        save.stats.clues_seen,
        save.stats.clues_worked_out,
        lines,
        save.runner.history.len(),
        save.stats.items_examined,
        save.stats.pause_count
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_save_ids_reject_traversal_and_punctuation() {
        assert!(is_valid_save_id("save-1796694080509"));
        assert!(is_valid_save_id("bell_before_dusk_1"));
        assert!(!is_valid_save_id(""));
        assert!(!is_valid_save_id("../escape"));
        assert!(!is_valid_save_id("save.json"));
        assert!(!is_valid_save_id("Save-Upper"));
    }

    #[test]
    fn write_list_read_and_delete_round_trip_with_full_history() {
        let dir = tempfile::tempdir().expect("tempdir");
        let story: Story = serde_json::from_str(
            r#"{
              "title": "The Bell Before Dusk",
              "hook": "The moon-bell is gone from its tower.",
              "truth": "The reeve took it.",
              "culprit": "reeve1",
              "motive": "Debt",
              "scenes": [
                {
                  "id": "opening", "place": "The market square",
                  "dressing": [], "danger": "Watch", "music": "Calm"
                },
                {
                  "id": "tower", "place": "The bell tower",
                  "dressing": [], "danger": "Heights", "music": "Tense"
                }
              ],
              "characters": [],
              "evidence": [],
              "beats": []
            }"#,
        )
        .expect("minimal story");
        let save = SavedAdventure {
            schema: SAVED_ADVENTURE_SCHEMA,
            id: "save-1000".to_owned(),
            saved_at_ms: 1000,
            title: story.title.clone(),
            hook: story.hook.clone(),
            scene_index: 2,
            scene_count: story.scenes.len(),
            place_id: "tower".to_owned(),
            place_label: "The bell tower".to_owned(),
            clues_found: 2,
            party: vec![SavedHero {
                hero_id: 6,
                persona: "hero-6".to_owned(),
                name: "Maren".to_owned(),
                species: "Tiefling".to_owned(),
                class: "Cleric".to_owned(),
                look_key: "abcd1234".to_owned(),
                portrait: Some("portrait-6.png".to_owned()),
                reference_sheet: Some("ref-6.png".to_owned()),
                vitals: None,
                backstory: df_playground::pages::creation::HeroBackstory {
                    quick: "Sworn to the lantern temple.".to_owned(),
                    details: "Keeps a silver heron charm.".to_owned(),
                },
                base_backstory: Default::default(),
                base_picks: BTreeMap::from([("class".to_owned(), "cleric".to_owned())]),
                hero_revision: 2,
            }],
            story,
            transcript: vec![
                SavedLine {
                    speaker: None,
                    text: "The moon-bell is gone.".to_owned(),
                },
                SavedLine {
                    speaker: Some("hero-6".to_owned()),
                    text: "I examine the charge.".to_owned(),
                },
            ],
            runner: RunnerResumeState {
                history: vec!["hero-6: I examine the charge.".to_owned()],
                arrived: 0,
                step: 4,
                opening: false,
                after: Some("hero-6".to_owned()),
                story_struck: None,
                place_presence: BTreeMap::from([(
                    "tower".to_owned(),
                    vec!["elf".to_owned(), "wizard".to_owned()],
                )]),
                stage: None,
                stage_number: None,
                stage_look: None,
            },
            world: SavedWorld::default(),
            artifacts: SavedArtifacts {
                scene_plates: vec!["story-0834a2a8-opening.png".to_owned()],
                item_closeups: vec![SavedArtifactRef {
                    id: "folded_charge".to_owned(),
                    name: "Folded sealed charge".to_owned(),
                    place: "opening".to_owned(),
                    picture: Some("item-folded_charge.png".to_owned()),
                    evidence: Some("evidence_sealed_charge".to_owned()),
                }],
                gallery_sheets: Vec::new(),
                hero_sheets: BTreeMap::from([("hero-6".to_owned(), "ref-6.png".to_owned())]),
            },
            stats: SessionStats {
                started_at_ms: 500,
                elapsed_ms: 500,
                pause_count: 1,
                turns_played: 4,
                lines_heard: 2,
                clues_seen: 2,
                clues_worked_out: 1,
                places_visited: 2,
                dangers_faced: 1,
                items_examined: 1,
                companions_gained: 1,
            },
        };

        write_save(dir.path(), &save).expect("write");
        let list = list_summaries(dir.path());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "save-1000");
        assert_eq!(list[0].scene_index, 2);
        assert_eq!(list[0].clues_found, 2);
        assert_eq!(list[0].party_names, vec!["Maren"]);

        let loaded = read_save(dir.path(), "save-1000").expect("read");
        assert_eq!(loaded.transcript.len(), 2);
        assert_eq!(loaded.runner.step, 4);
        assert_eq!(loaded.runner.history, vec!["hero-6: I examine the charge."]);
        assert_eq!(loaded.place_id, "tower");
        assert_eq!(
            loaded.party[0].backstory.quick,
            "Sworn to the lantern temple."
        );
        assert_eq!(loaded.artifacts.item_closeups.len(), 1);
        assert_eq!(loaded.stats.pause_count, 1);
        assert_eq!(loaded.stats.clues_worked_out, 1);

        assert!(delete_save(dir.path(), "save-1000").expect("delete"));
        assert!(list_summaries(dir.path()).is_empty());
    }

    #[test]
    fn dev_rewind_restores_earlier_step_and_trims_newer_snapshots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let story: Story = serde_json::from_str(
            r#"{
              "title": "The Bell Before Dusk",
              "hook": "The moon-bell is gone.",
              "truth": "The reeve took it.",
              "culprit": "reeve1",
              "motive": "Debt",
              "scenes": [
                {
                  "id": "opening", "place": "Market Square",
                  "dressing": [], "danger": "Watch", "music": "Calm"
                }
              ],
              "characters": [],
              "evidence": [],
              "beats": []
            }"#,
        )
        .expect("story");
        for step in [1_u64, 2, 3] {
            let save = SavedAdventure {
                schema: SAVED_ADVENTURE_SCHEMA,
                id: "save-rewind".to_owned(),
                saved_at_ms: 1000 + step,
                title: story.title.clone(),
                hook: story.hook.clone(),
                scene_index: 1,
                scene_count: 1,
                place_id: "opening".to_owned(),
                place_label: "Market Square".to_owned(),
                clues_found: usize::try_from(step).unwrap_or(0),
                party: Vec::new(),
                story: story.clone(),
                transcript: vec![SavedLine {
                    speaker: None,
                    text: format!("Step {step}"),
                }],
                runner: RunnerResumeState {
                    step,
                    history: vec![format!("turn {step}")],
                    ..Default::default()
                },
                world: SavedWorld::default(),
                artifacts: SavedArtifacts::default(),
                stats: SessionStats::default(),
            };
            write_save(dir.path(), &save).expect("write step");
        }
        let points = list_rewind_points(dir.path(), "save-rewind").expect("points");
        assert_eq!(points.len(), 3);

        let rewound = rewind_save(dir.path(), "save-rewind", RewindTarget::StepsBack(1))
            .expect("rewind 1 step back");
        assert_eq!(rewound.runner.step, 2);
        assert_eq!(rewound.clues_found, 2);
        assert_eq!(
            read_save(dir.path(), "save-rewind")
                .expect("read")
                .runner
                .step,
            2
        );

        let remaining = list_rewind_points(dir.path(), "save-rewind").expect("points after");
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining.last().map(|p| p.step), Some(2));
    }

    #[test]
    fn save_id_rejects_windows_reserved_dos_device_names_and_read_rejects_oversize_and_symlinks() {
        for reserved in ["con", "prn", "aux", "nul", "com1", "com9", "lpt1", "lpt9"] {
            assert!(
                !is_valid_save_id(reserved),
                "reserved DOS device name {reserved} must be rejected"
            );
            assert!(matches!(
                read_save(Path::new("."), reserved),
                Err(SeatError::NothingToContinue)
            ));
        }
        assert!(is_valid_save_id("console-1"));
        assert!(is_valid_save_id("save-12345"));

        let dir = tempfile::tempdir().expect("tempdir");
        let big = dir.path().join("oversized.json");
        std::fs::write(&big, vec![b'x'; 512]).expect("write oversized");
        assert!(matches!(
            read_save_with_limit(dir.path(), "oversized", 128),
            Err(SeatError::Storage {
                cause: IoCause::InvalidData
            })
        ));

        let outside = dir.path().join("outside-target.txt");
        std::fs::write(&outside, b"{}").expect("write outside");
        let link = dir.path().join("linked.json");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
        if linked {
            assert!(matches!(
                read_save(dir.path(), "linked"),
                Err(SeatError::Storage {
                    cause: IoCause::InvalidData
                })
            ));
        }
    }
}
