//! The battle's effect library and the page's effect log. The library is
//! `assets/battle/vfx/manifest.json` and the sprite pictures it names
//! (`df_battlefield::vfx::VfxManifest`); the host serves only those files, so a request reaches
//! nothing the manifest does not list. The page reports each effect it plays (its start and end on
//! the page's clock) and the host records them as `BATTLE vfx` lines, beside the battle's own.
use std::collections::BTreeSet;
use std::path::{Path as FilePath, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use df_battlefield::intro::INTRO_RECIPE;
use df_battlefield::vfx::VfxManifest;
use df_battlefield::wire::{VFX_MANIFEST_FILE, VfxLogEntry, VfxLogReport};

use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};

/// The effect library's folder in the battle assets folder.
pub const VFX_DIRECTORY: &str = "vfx";
/// The most entries one report is recorded with; the rest are counted as dropped.
pub const MOST_LOG_ENTRIES: usize = 512;

/// The files of the library `manifest` names: itself and every sprite picture.
pub fn library_files(manifest: &VfxManifest) -> Vec<&str> {
    std::iter::once(VFX_MANIFEST_FILE)
        .chain(manifest.sprites.art.values().map(|art| art.file.as_str()))
        .collect()
}

/// The library manifest in `assets_directory`, or why it cannot be read.
pub fn read_manifest(assets_directory: &FilePath) -> Result<VfxManifest, String> {
    let path = assets_directory.join(VFX_DIRECTORY).join(VFX_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: VfxManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

/// The feature events the effect library has a look for: its `features` keys, by the rules'
/// event name (`rage`, `sneak_attack`). The feed shows each as an effect
/// (`crate::feed::cue_of`). The library is read again when it is saved, looked at most every
/// [`FEATURE_RECHECK`]; a save that cannot be read keeps the last good keys and is logged.
struct FeatureKeys {
    assets_directory: PathBuf,
    state: Mutex<FeatureState>,
}

#[derive(Default)]
struct FeatureState {
    looked: Option<Instant>,
    modified: Option<SystemTime>,
    keys: Arc<BTreeSet<String>>,
}

/// How often the effect library's file is looked at for a save.
pub const FEATURE_RECHECK: std::time::Duration = std::time::Duration::from_millis(250);

/// The process's effect library, once the host installs its assets folder.
static FEATURES: OnceLock<FeatureKeys> = OnceLock::new();

/// Makes the effect library in `assets_directory` the one the feed reads its feature events from,
/// for the life of the process; a second install is ignored. Without one no event is a feature's.
pub fn install(assets_directory: &FilePath) {
    let _ = FEATURES.set(FeatureKeys {
        assets_directory: assets_directory.to_path_buf(),
        state: Mutex::new(FeatureState::default()),
    });
}

/// The feature events of the installed effect library (empty without one).
pub fn feature_events() -> Arc<BTreeSet<String>> {
    let Some(library) = FEATURES.get() else {
        return Arc::default();
    };
    let mut state = library
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if state
        .looked
        .is_some_and(|looked| now.duration_since(looked) < FEATURE_RECHECK)
    {
        return Arc::clone(&state.keys);
    }
    state.looked = Some(now);
    let path = library
        .assets_directory
        .join(VFX_DIRECTORY)
        .join(VFX_MANIFEST_FILE);
    let modified = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok();
    if modified.is_some() && modified == state.modified {
        return Arc::clone(&state.keys);
    }
    state.modified = modified;
    match read_manifest(&library.assets_directory) {
        Ok(manifest) => {
            state.keys = Arc::new(manifest.features.into_keys().collect());
            record(format!(
                "BATTLE vfx features loaded count={}",
                state.keys.len()
            ));
        }
        Err(error) => record(format!(
            "BATTLE vfx features_unreadable kept={} error={error:?}",
            state.keys.len()
        )),
    }
    Arc::clone(&state.keys)
}

/// The `BATTLE vfx` line of one played effect part on `level`.
pub fn log_line(level: &str, entry: &VfxLogEntry) -> String {
    let hit = entry
        .hit
        .map_or("none", |hit| if hit { "true" } else { "false" });
    // `at_ms` is the page's clock for every line; `play_ms` the battle's, for a part it timed.
    let play = entry
        .play_ms
        .map_or_else(String::new, |play_ms| format!(" play_ms={play_ms:.0}"));
    format!(
        "BATTLE vfx {} level={} seq={} recipe={} part={} at_ms={:.0} duration_ms={:.0} \
         hit={hit}{play}",
        entry.phase.key(),
        sanitize_log_token(level),
        entry.seq,
        sanitize_log_token(&entry.recipe),
        sanitize_log_token(&entry.part),
        entry.at_ms,
        entry.duration_ms,
    )
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `wire::path::VFX_FILE`: a file of the library, when its manifest lists it.
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let listed = tokio::task::spawn_blocking(move || {
        read_manifest(&assets).map(|manifest| {
            let listed = library_files(&manifest).contains(&file.as_str());
            (manifest, file, listed)
        })
    })
    .await;
    let (manifest, file, listed) = match listed {
        Ok(Ok(read)) => read,
        Ok(Err(error)) => {
            record(format!("BATTLE vfx manifest_unreadable error={error:?}"));
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if !listed {
        record(format!(
            "BATTLE vfx file_refused file={}",
            sanitize_log_token(&file)
        ));
        return StatusCode::NOT_FOUND.into_response();
    }
    if file == VFX_MANIFEST_FILE {
        let unresolved = manifest.sprites.unresolved_art();
        let fallback_count = manifest
            .sprites
            .missing_art()
            .len()
            .saturating_sub(unresolved.len());
        let missing_label = if unresolved.is_empty() {
            "none".to_owned()
        } else {
            unresolved.join(",")
        };
        record(format!(
            "BATTLE vfx manifest served families={} spells={} attacks={} art={} missing_art={} \
             fallback_art={fallback_count}",
            manifest.families.len(),
            manifest.spells.len(),
            manifest.attacks.len(),
            manifest.sprites.art.len(),
            missing_label,
        ));
    }
    let policy = if file == VFX_MANIFEST_FILE {
        CachePolicy::Revalidate
    } else {
        CachePolicy::StaticAsset
    };
    let root = host.assets_directory().join(VFX_DIRECTORY);
    let path: PathBuf = root.join(&file);
    send_file_cached(root, path, &file, policy, &headers).await
}

/// POST `wire::path::VFX_LOG`: records the page's played effects on `level`.
pub async fn log(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if host
        .seats()
        .check_telemetry_for_level(&headers, &level)
        .await
        .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "seat or display authorization required",
        )
            .into_response();
    }
    if host.catalog().level(&level).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut report: VfxLogReport = match serde_json::from_str(&body) {
        Ok(report) => report,
        Err(error) => {
            record(format!(
                "BATTLE vfx log_refused level={} error={:?}",
                sanitize_log_token(&level),
                error.to_string(),
            ));
            return StatusCode::BAD_REQUEST.into_response();
        }
    };
    let has_intro = report
        .entries
        .iter()
        .any(|entry| entry.recipe == INTRO_RECIPE);
    if has_intro
        && host
            .seats()
            .check_display_or_host_for_level(&headers, &level)
            .await
            .is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            "display or host authorization required for intro reports",
        )
            .into_response();
    }
    let dropped = report.entries.len().saturating_sub(MOST_LOG_ENTRIES);
    report.entries.truncate(MOST_LOG_ENTRIES);
    // The opening's beats are `BATTLE intro` lines, and its end releases the battle's hold.
    let report = crate::intro::take_page_reports(&host, &level, report).await;
    for entry in &report.entries {
        record(log_line(&level, entry));
    }
    if dropped > 0 {
        record(format!(
            "BATTLE vfx log_dropped level={} entries={dropped}",
            sanitize_log_token(&level),
        ));
    }
    StatusCode::NO_CONTENT.into_response()
}
