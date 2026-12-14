//! The scene manifests of the battle assets (`<assets>/scenes/*.json`, agent D's): the one whose
//! `resources.battle.level_id` is a level gives its scene id, its look (roof cutaway,
//! tilt-shift and colour grade) and its camera follow (`camera.follow`), which the page applies,
//! and how its battlefield is fitted to the floor (`grid`, a [`GridFit`]). The look is read on
//! each state request, so a saved edit shows at the next poll; the fit when the host lays the
//! level's grid at start. The manifest with `resources.battle.default` true names the level the
//! pages show when they ask for none.
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::Value;

use df_battlefield::wire::{
    AudioMix, CutawaySettings, FollowSettings, FootstepSettings, GradeSettings, PatinaSettings,
    SceneView, TiltShiftSettings,
};

use crate::floor::GridFit;

/// The scene manifests' folder in the battle assets.
const SCENES_FOLDER: &str = "scenes";

/// Upper bound on cached manifest entries across temporary/test directories.
const MAX_CACHED_MANIFESTS: usize = 512;

#[derive(Clone)]
struct CachedManifest {
    name: String,
    mtime: Option<SystemTime>,
    len: u64,
    parsed: Result<Option<Value>, String>,
}

fn manifest_cache() -> &'static Mutex<HashMap<PathBuf, CachedManifest>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedManifest>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Fast stat-only fingerprint of `<assets>/scenes/*.json` keyed by `(name, mtime, len)`, used to
/// invalidate cached `BattleView`s when a scene manifest is edited on disk.
pub(crate) fn manifests_fingerprint(assets: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(assets.join(SCENES_FOLDER)) else {
        return 0;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.len().hash(&mut hasher);
    for file in files {
        let name = file
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        name.hash(&mut hasher);
        if let Ok(meta) = std::fs::metadata(&file) {
            meta.len().hash(&mut hasher);
            meta.modified().ok().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The scene of `level`, if a manifest names it; a manifest that cannot be read is reported as
/// `file: why` and skipped.
pub fn scene_for(assets: &Path, level: &str) -> (Option<SceneView>, Vec<String>) {
    let (manifests, mut problems) = battle_manifests(assets);
    for (name, battle) in manifests {
        if battle.get("level_id").and_then(Value::as_str) != Some(level) {
            continue;
        }
        match scene_view(&battle) {
            Ok(scene) => return (Some(scene), problems),
            Err(error) => problems.push(format!("scene {name}: {error}")),
        }
    }
    (None, problems)
}

/// The file of the first scene manifest (by file name) naming `level`.
pub fn scene_file_for(assets: &Path, level: &str) -> Option<PathBuf> {
    battle_manifests(assets)
        .0
        .into_iter()
        .find(|(_, battle)| battle.get("level_id").and_then(Value::as_str) == Some(level))
        .map(|(name, _)| assets.join(SCENES_FOLDER).join(name))
}

/// How `level`'s battlefield is fitted to its floor: the `grid` of the first manifest naming it
/// that has one, else the default fit. A `grid` that cannot be read is reported as `file: why`
/// and skipped.
pub fn grid_fit_for(assets: &Path, level: &str) -> (GridFit, Vec<String>) {
    let (manifests, mut problems) = battle_manifests(assets);
    for (name, battle) in manifests {
        if battle.get("level_id").and_then(Value::as_str) != Some(level) {
            continue;
        }
        let Some(grid) = battle.get("grid").filter(|grid| !grid.is_null()) else {
            continue;
        };
        match serde_json::from_value::<GridFit>(grid.clone()) {
            Ok(fit) => return (fit, problems),
            Err(error) => problems.push(format!("scene {name}: grid: {error}")),
        }
    }
    (GridFit::default(), problems)
}

/// The level of the first manifest (by file name) whose `resources.battle.default` is true: the
/// demo the pages open without a `?level=`.
pub fn default_level(assets: &Path) -> Option<String> {
    battle_manifests(assets)
        .0
        .into_iter()
        .filter(|(_, battle)| battle.get("default").and_then(Value::as_bool) == Some(true))
        .find_map(|(_, battle)| {
            battle
                .get("level_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
}

/// Each scene manifest's file name and `resources.battle`, by file name, and the manifests that
/// could not be read, as `scene file: why`. Manifests without `resources.battle` are left out.
/// Parsed manifests are cached by `(path, name, mtime, len)` so repeated state requests avoid
/// re-reading and re-parsing unchanged JSON files while still reflecting live edits immediately.
fn battle_manifests(assets: &Path) -> (Vec<(String, Value)>, Vec<String>) {
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(assets.join(SCENES_FOLDER)) else {
        return (Vec::new(), problems);
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    let cache = manifest_cache();
    let mut manifests = Vec::new();
    for file in files {
        let name = file
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let stat = std::fs::metadata(&file)
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        if let Some((mtime, len)) = stat {
            let hit = {
                let guard = cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard
                    .get(&file)
                    .filter(|entry| entry.name == name && entry.mtime == mtime && entry.len == len)
                    .map(|entry| entry.parsed.clone())
            };
            if let Some(parsed) = hit {
                match parsed {
                    Ok(Some(battle)) => manifests.push((name, battle)),
                    Ok(None) => {}
                    Err(error) => problems.push(format!("scene {name}: {error}")),
                }
                continue;
            }
        }
        let parsed = std::fs::read(&file)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())
            })
            .map(|manifest| manifest.pointer("/resources/battle").cloned());
        if let Some((mtime, len)) = stat {
            let mut guard = cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.len() >= MAX_CACHED_MANIFESTS && !guard.contains_key(&file) {
                guard.clear();
            }
            guard.insert(
                file,
                CachedManifest {
                    name: name.clone(),
                    mtime,
                    len,
                    parsed: parsed.clone(),
                },
            );
        }
        match parsed {
            Ok(Some(battle)) => manifests.push((name, battle)),
            Ok(None) => {}
            Err(error) => problems.push(format!("scene {name}: {error}")),
        }
    }
    (manifests, problems)
}

fn scene_view(battle: &Value) -> Result<SceneView, String> {
    let scene_id = battle
        .get("scene_id")
        .and_then(Value::as_str)
        .ok_or("no scene_id")?
        .to_owned();
    let read = |pointer: &str| battle.pointer(pointer).filter(|value| !value.is_null());
    let cutaway = read("/cutaway")
        .map(CutawaySettings::deserialize)
        .transpose()
        .map_err(|error| format!("cutaway: {error}"))?;
    let tilt_shift = read("/post/tilt_shift")
        .map(TiltShiftSettings::deserialize)
        .transpose()
        .map_err(|error| format!("post.tilt_shift: {error}"))?;
    let grade = read("/post/grade")
        .map(GradeSettings::deserialize)
        .transpose()
        .map_err(|error| format!("post.grade: {error}"))?;
    let patina = read("/post/patina")
        .map(PatinaSettings::deserialize)
        .transpose()
        .map_err(|error| format!("post.patina: {error}"))?;
    let follow = read("/camera/follow")
        .map(FollowSettings::deserialize)
        .transpose()
        .map_err(|error| format!("camera.follow: {error}"))?;
    let ambience = read("/audio/ambience")
        .map(String::deserialize)
        .transpose()
        .map_err(|error| format!("audio.ambience: {error}"))?;
    let mix = read("/audio/mix")
        .map(AudioMix::deserialize)
        .transpose()
        .map_err(|error| format!("audio.mix: {error}"))?;
    let footsteps = read("/footsteps")
        .map(FootstepSettings::deserialize)
        .transpose()
        .map_err(|error| format!("footsteps: {error}"))?;
    Ok(SceneView {
        scene_id,
        outdoors: read("/outdoors").and_then(Value::as_bool).unwrap_or(false),
        cutaway,
        tilt_shift,
        grade,
        patina,
        follow,
        ambience,
        mix,
        footsteps,
    })
}
