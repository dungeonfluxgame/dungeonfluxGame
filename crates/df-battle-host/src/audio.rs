//! The battle's sound library and the page's sound log. The library is
//! `assets/battle/audio/manifest.json` and the files it lists (`df_battlefield::audio::
//! AudioManifest`), each named `<source>/<path>` where the manifest's `sources` say which folder a
//! source is (the library's own folder, or the shared UI effects); the host serves only listed
//! files, so a request reaches nothing the manifest does not list. The page reports each sound it
//! plays, stops, ducks under or drops, with when it reaches the speakers and when its visual
//! starts, and the host records them as `BATTLE audio` lines beside the battle's own. In
//! development the page saves a scene's sound mix into its scene manifest (`audio.mix`).
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use df_battlefield::audio::{AudioManifest, Bus, split_file};
use df_battlefield::wire::{AUDIO_MANIFEST_FILE, AudioLogEntry, AudioLogReport, AudioMix};

use crate::routes::{BattleHost, CachePolicy, sanitize_log_token, send_file_cached};
use crate::scene::scene_file_for;
use crate::vfx::MOST_LOG_ENTRIES;

/// The sound library's folder in the battle assets folder.
pub const AUDIO_DIRECTORY: &str = "audio";

/// The library manifest in `assets_directory`, or why it cannot be read.
pub fn read_manifest(assets_directory: &FilePath) -> Result<AudioManifest, String> {
    let path = assets_directory
        .join(AUDIO_DIRECTORY)
        .join(AUDIO_MANIFEST_FILE);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let manifest: AudioManifest =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    manifest.validate().map_err(|error| error.to_string())?;
    Ok(manifest)
}

/// Where `file` (the manifest, or a `<source>/<path>` the manifest lists) is under
/// `assets_directory`; `None` for a file the manifest does not list.
pub fn file_path(
    assets_directory: &FilePath,
    manifest: &AudioManifest,
    file: &str,
) -> Option<PathBuf> {
    let library = assets_directory.join(AUDIO_DIRECTORY);
    if file == AUDIO_MANIFEST_FILE {
        return Some(library.join(AUDIO_MANIFEST_FILE));
    }
    if !manifest.files().any(|listed| listed == file) {
        return None;
    }
    let (source, path) = split_file(file)?;
    Some(library.join(manifest.sources.get(source)?).join(path))
}

/// A bare relative asset directory such as `battle` has an empty
/// parent. Resolve that parent as the working directory so the sound
/// and music routes can still canonicalize and check the shared root.
pub(crate) fn shared_root(assets: &FilePath) -> &FilePath {
    match assets.parent() {
        Some(parent) if parent.as_os_str().is_empty() => FilePath::new("."),
        Some(parent) => parent,
        None => assets,
    }
}

/// Resolves `(containment_root, candidate_path)` for `file`, verifying that the source directory
/// remains inside the shared assets root (never escaping via `..` or symlinks).
fn file_root_and_path(
    assets_directory: &FilePath,
    manifest: &AudioManifest,
    file: &str,
) -> Option<(PathBuf, PathBuf)> {
    let library = assets_directory.join(AUDIO_DIRECTORY);
    if file == AUDIO_MANIFEST_FILE {
        return Some((library.clone(), library.join(AUDIO_MANIFEST_FILE)));
    }
    if !manifest.files().any(|listed| listed == file) {
        return None;
    }
    let (source, rel_path) = split_file(file)?;
    let source_spec = manifest.sources.get(source)?;
    let source_root = library.join(source_spec);
    let allowed_base = shared_root(assets_directory);
    let canonical_base = std::fs::canonicalize(allowed_base).ok()?;
    let canonical_source = std::fs::canonicalize(&source_root).ok()?;
    if !canonical_source.starts_with(&canonical_base) {
        return None;
    }
    Some((canonical_source.clone(), canonical_source.join(rel_path)))
}

/// The `BATTLE audio` line of one sound on `level`. `offset_ms` is when it is heard less when
/// its visual starts (positive: the sound is late).
pub fn log_line(level: &str, entry: &AudioLogEntry) -> String {
    let seq = entry
        .seq
        .map_or_else(|| "none".to_owned(), |seq| seq.to_string());
    let (visual, offset) = entry.visual_ms.map_or_else(
        || ("none".to_owned(), "none".to_owned()),
        |visual_ms| {
            (
                format!("{visual_ms:.0}"),
                format!("{:.0}", entry.at_ms - visual_ms),
            )
        },
    );
    let bus = entry.bus.map_or("none", Bus::key);
    let gain = entry
        .gain_db
        .map_or_else(|| "none".to_owned(), |gain_db| format!("{gain_db:.1}"));
    format!(
        "BATTLE audio {} level={} sound={} seq={seq} cause={} at_ms={:.0} visual_ms={visual} \
         offset_ms={offset} duration_ms={:.0} pan={:.2} bus={bus} gain_db={gain}",
        entry.verb.key(),
        sanitize_log_token(level),
        sanitize_log_token(&entry.sound),
        sanitize_log_token(&entry.cause),
        entry.at_ms,
        entry.duration_ms,
        entry.pan,
    )
}

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// GET `wire::path::AUDIO_FILE`: a file of the library, when its manifest lists it.
pub async fn file(
    State(host): State<Arc<BattleHost>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    let assets = host.assets_directory().to_owned();
    let wanted = file.clone();
    let found = tokio::task::spawn_blocking(move || {
        read_manifest(&assets).map(|manifest| {
            let resolved = file_root_and_path(&assets, &manifest, &wanted);
            (manifest, resolved)
        })
    })
    .await;
    let (manifest, resolved) = match found {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => {
            record(format!("BATTLE audio manifest_unreadable error={error:?}"));
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Some((root, path)) = resolved else {
        record(format!(
            "BATTLE audio file_refused file={}",
            sanitize_log_token(&file)
        ));
        return StatusCode::NOT_FOUND.into_response();
    };
    if file == AUDIO_MANIFEST_FILE {
        record(format!(
            "BATTLE audio manifest served sounds={} ambience={}",
            manifest.sounds.len(),
            manifest.ambience.len(),
        ));
    }
    let policy = if file == AUDIO_MANIFEST_FILE {
        CachePolicy::Revalidate
    } else {
        CachePolicy::StaticAsset
    };
    send_file_cached(root, path, &file, policy, &headers).await
}

/// POST `wire::path::AUDIO_LOG`: records the page's sounds on `level`.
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
    let report: AudioLogReport = match serde_json::from_str(&body) {
        Ok(report) => report,
        Err(error) => {
            record(format!(
                "BATTLE audio log_refused level={} error={:?}",
                sanitize_log_token(&level),
                error.to_string(),
            ));
            return StatusCode::BAD_REQUEST.into_response();
        }
    };
    for entry in report.entries.iter().take(MOST_LOG_ENTRIES) {
        record(log_line(&level, entry));
    }
    let dropped = report.entries.len().saturating_sub(MOST_LOG_ENTRIES);
    if dropped > 0 {
        record(format!(
            "BATTLE audio log_dropped level={} entries={dropped}",
            sanitize_log_token(&level),
        ));
    }
    StatusCode::NO_CONTENT.into_response()
}

/// Why a scene's mix was not saved.
#[derive(Debug, PartialEq)]
pub enum MixSaveError {
    /// A level outside [`AudioMix::SILENT_DB`]..=[`AudioMix::LOUDEST_DB`], or not a number.
    Invalid,
    /// No scene manifest names the level.
    NoScene,
    /// The manifest could not be read or written.
    Unreadable(String),
    /// The manifest has no single `"audio": {` block (in `resources.battle`) to put the mix in.
    NoAudioBlock,
    /// The edited manifest would differ from the old one in more than `audio.mix`.
    Mismatch,
}

impl std::fmt::Display for MixSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => write!(formatter, "a level is not a number from -60 to 6 dB"),
            Self::NoScene => write!(formatter, "no scene manifest names the level"),
            Self::Unreadable(why) => write!(formatter, "the scene manifest: {why}"),
            Self::NoAudioBlock => {
                write!(
                    formatter,
                    "the scene manifest has no single \"audio\" block"
                )
            }
            Self::Mismatch => write!(formatter, "the edit would change more than audio.mix"),
        }
    }
}

/// `mix` as the manifest keeps it: each level to a tenth of a decibel.
fn mix_value(mix: &AudioMix) -> Value {
    let tenth = |level: f32| (f64::from(level) * 10.0).round() / 10.0;
    serde_json::json!({
        "master": tenth(mix.master),
        "music": tenth(mix.music),
        "ambience": tenth(mix.ambience),
        "sfx": tenth(mix.sfx),
        "voice": tenth(mix.voice),
        "ui": tenth(mix.ui),
    })
}

/// The scene manifest `text` with `mix` as its `resources.battle.audio.mix`. Only the lines of the
/// `"audio": {` block change (rewritten at their indent); the result is read back and must equal
/// the old manifest with only the mix set, so nothing else of a file other people edit moves.
pub fn with_mix(text: &str, mix: &AudioMix) -> Result<String, MixSaveError> {
    if !mix.is_valid() {
        return Err(MixSaveError::Invalid);
    }
    let mut expected: Value =
        serde_json::from_str(text).map_err(|error| MixSaveError::Unreadable(error.to_string()))?;
    let Some(audio) = expected
        .pointer_mut("/resources/battle/audio")
        .and_then(Value::as_object_mut)
    else {
        return Err(MixSaveError::NoAudioBlock);
    };
    audio.insert("mix".to_owned(), mix_value(mix));
    let audio = Value::Object(audio.clone());
    let lines: Vec<&str> = text.split('\n').collect();
    let mut opening = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.trim() == "\"audio\": {");
    let (Some((start, line)), None) = (opening.next(), opening.next()) else {
        return Err(MixSaveError::NoAudioBlock);
    };
    let indent = &line[..line.len() - line.trim_start().len()];
    let Some(end) = (start + 1..lines.len()).find(|&index| {
        lines[index]
            .strip_prefix(indent)
            .is_some_and(|rest| rest.starts_with('}'))
    }) else {
        return Err(MixSaveError::NoAudioBlock);
    };
    let closing = &lines[end][indent.len() + 1..];
    let rendered = serde_json::to_string_pretty(&audio)
        .map_err(|error| MixSaveError::Unreadable(error.to_string()))?;
    let rendered: Vec<&str> = rendered.lines().collect();
    let mut block = vec![format!("{indent}\"audio\": {{")];
    for inner in &rendered[1..rendered.len().saturating_sub(1)] {
        block.push(format!("{indent}{inner}"));
    }
    block.push(format!("{indent}}}{closing}"));
    let edited = lines[..start]
        .iter()
        .map(|line| (*line).to_owned())
        .chain(block)
        .chain(lines[end + 1..].iter().map(|line| (*line).to_owned()))
        .collect::<Vec<_>>()
        .join("\n");
    let reread: Value = serde_json::from_str(&edited).map_err(|_| MixSaveError::Mismatch)?;
    if reread != expected {
        return Err(MixSaveError::Mismatch);
    }
    Ok(edited)
}

/// Writes `mix` into the scene manifest naming `level` under `assets_directory`; the manifest's
/// file name when saved.
fn save_mix_file(
    assets_directory: &FilePath,
    level: &str,
    mix: &AudioMix,
) -> Result<String, MixSaveError> {
    let path = scene_file_for(assets_directory, level).ok_or(MixSaveError::NoScene)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| MixSaveError::Unreadable(error.to_string()))?;
    let edited = with_mix(&text, mix)?;
    std::fs::write(&path, edited).map_err(|error| MixSaveError::Unreadable(error.to_string()))?;
    Ok(path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned()))
}

/// POST `wire::path::AUDIO_MIX` (development): saves `level`'s sound mix into its scene manifest.
pub async fn save_mix(
    State(host): State<Arc<BattleHost>>,
    Path(level): Path<String>,
    body: String,
) -> Response {
    let mix: AudioMix = match serde_json::from_str(&body) {
        Ok(mix) => mix,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    let assets = host.assets_directory().to_owned();
    let wanted = level.clone();
    let saved = tokio::task::spawn_blocking(move || save_mix_file(&assets, &wanted, &mix)).await;
    let [master, music, ambience, sfx, voice, ui] = mix.levels();
    match saved {
        Ok(Ok(file)) => {
            record(format!(
                "BATTLE audio mix_saved level={} scene={} master={master:.1} music={music:.1} \
                 ambience={ambience:.1} sfx={sfx:.1} voice={voice:.1} ui={ui:.1}",
                sanitize_log_token(&level),
                sanitize_log_token(&file),
            ));
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Err(error)) => {
            record(format!(
                "BATTLE audio mix_refused level={} error={}",
                sanitize_log_token(&level),
                sanitize_log_token(&error.to_string()),
            ));
            let status = match error {
                MixSaveError::Invalid => StatusCode::BAD_REQUEST,
                MixSaveError::NoScene => StatusCode::NOT_FOUND,
                MixSaveError::Unreadable(_) => StatusCode::INTERNAL_SERVER_ERROR,
                MixSaveError::NoAudioBlock | MixSaveError::Mismatch => StatusCode::CONFLICT,
            };
            (status, error.to_string()).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
