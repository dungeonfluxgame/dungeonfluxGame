//! Persisted expression manifest types, path conventions, and atomic read/write helpers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::cues::{EXPRESSION_TALKING_KEY, TIER_1_KEYS, TIER_2_KEYS, fallback_mood_key};
use crate::atomic_file::write_atomically;

/// Subdirectory under `<players_dir>` where character expression manifests and RGBA PNG frames
/// live.
pub const EXPRESSIONS_DIRECTORY: &str = "expressions";

/// Canonical file name of an actor's expression manifest JSON.
pub const EXPRESSION_MANIFEST_FILE: &str = "manifest.json";

/// Schema version stamped onto persisted [`ExpressionManifest`] files.
pub const EXPRESSION_MANIFEST_SCHEMA_VERSION: u8 = 1;

const MAX_ACTOR_KEY_LEN: usize = 64;

/// Lifecycle state of one mood/talking 3-frame expression set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpressionSetStatus {
    Pending,
    Generating,
    Ready,
    Failed,
}

/// One mood or talking strip entry in an [`ExpressionManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpressionSetEntry {
    pub key: String,
    pub tier: u8,
    pub status: ExpressionSetStatus,
    pub frames: Vec<String>,
}

/// Persisted expression manifest for one actor (`hero-<id>` or `npc-<id>`), stored atomically at
/// `<players_dir>/expressions/<actor_key>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpressionManifest {
    pub schema_version: u8,
    pub actor_key: String,
    pub portrait_revision: String,
    pub tier1_complete: bool,
    pub tier2_complete: bool,
    pub sets: BTreeMap<String, ExpressionSetEntry>,
}

impl ExpressionManifest {
    /// Creates a fresh pending manifest pre-populated with all 14 Tier 1 + Tier 2 expression sets.
    #[must_use]
    pub fn pending(actor_key: impl Into<String>, portrait_revision: impl Into<String>) -> Self {
        let mut manifest = Self {
            schema_version: EXPRESSION_MANIFEST_SCHEMA_VERSION,
            actor_key: actor_key.into(),
            portrait_revision: portrait_revision.into(),
            tier1_complete: false,
            tier2_complete: false,
            sets: BTreeMap::new(),
        };
        manifest.ensure_canonical_sets();
        manifest
    }

    /// Inserts pending placeholders for any missing canonical Tier 1 / Tier 2 expression keys.
    pub(in crate::creation::expressions) fn ensure_canonical_sets(&mut self) {
        for (tier, keys) in [(1u8, TIER_1_KEYS.as_slice()), (2u8, TIER_2_KEYS.as_slice())] {
            for &key in keys {
                self.sets
                    .entry(key.to_owned())
                    .or_insert_with(|| ExpressionSetEntry {
                        key: key.to_owned(),
                        tier,
                        status: ExpressionSetStatus::Pending,
                        frames: Vec::new(),
                    });
            }
        }
    }

    /// Recomputes `tier1_complete` and `tier2_complete` from the current set statuses and frames.
    pub fn recompute_completion(&mut self) {
        self.tier1_complete = TIER_1_KEYS.iter().all(|key| self.is_set_ready(key));
        self.tier2_complete = TIER_2_KEYS.iter().all(|key| self.is_set_ready(key));
    }

    /// Resolves the best ready frame path for `(emotion, speaking, beat_index)`:
    /// 1. If `speaking` and `"talking"` is `Ready`, returns `frames[beat_index % frames.len()]`.
    /// 2. Otherwise checks `emotion` directly.
    /// 3. If not `Ready`, falls back to [`fallback_mood_key(emotion)`].
    /// 4. If still not `Ready`, returns `None` so callers fall back to `ready-<id>.png` /
    ///    `portrait-<id>.png`.
    #[must_use]
    pub fn resolve_pose(&self, emotion: &str, speaking: bool, beat_index: usize) -> Option<&str> {
        if speaking && let Some(frame) = self.ready_frame(EXPRESSION_TALKING_KEY, beat_index) {
            return Some(frame);
        }
        let normalized = emotion.trim().to_ascii_lowercase();
        if !normalized.is_empty()
            && let Some(frame) = self.ready_frame(&normalized, beat_index)
        {
            return Some(frame);
        }
        let fallback = fallback_mood_key(&normalized);
        self.ready_frame(fallback, beat_index)
    }

    pub(in crate::creation::expressions) fn is_set_ready(&self, key: &str) -> bool {
        self.sets.get(key).is_some_and(|entry| {
            entry.status == ExpressionSetStatus::Ready && !entry.frames.is_empty()
        })
    }

    fn ready_frame(&self, key: &str, beat_index: usize) -> Option<&str> {
        let entry = self.sets.get(key)?;
        if entry.status != ExpressionSetStatus::Ready || entry.frames.is_empty() {
            return None;
        }
        Some(entry.frames[beat_index % entry.frames.len()].as_str())
    }
}

/// Canonical actor key for a player hero (`hero-<id>`).
#[must_use]
pub fn hero_actor_key(hero_id: u64) -> String {
    format!("hero-{hero_id}")
}

/// Returns `true` when `actor_key` is a safe single path segment (`1..=64` ASCII `[A-Za-z0-9_-]`).
#[must_use]
pub fn is_valid_actor_key(actor_key: &str) -> bool {
    !actor_key.is_empty()
        && actor_key.len() <= MAX_ACTOR_KEY_LEN
        && actor_key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Canonical directory holding an actor's expression manifest and normalized RGBA PNG frames
/// (`<players_dir>/expressions/<actor_key>`).
#[must_use]
pub fn actor_expressions_dir(players_dir: &Path, actor_key: &str) -> PathBuf {
    players_dir.join(EXPRESSIONS_DIRECTORY).join(actor_key)
}

/// Canonical on-disk path of an actor's expression manifest JSON
/// (`<players_dir>/expressions/<actor_key>/manifest.json`).
#[must_use]
pub fn actor_expressions_manifest_path(players_dir: &Path, actor_key: &str) -> PathBuf {
    actor_expressions_dir(players_dir, actor_key).join(EXPRESSION_MANIFEST_FILE)
}

/// File name of one sliced RGBA PNG frame (`<mood>-<1..3>.png`).
#[must_use]
pub fn expression_frame_file_name(mood_key: &str, frame_number: usize) -> String {
    format!("{mood_key}-{frame_number}.png")
}

/// Relative media path stored in [`ExpressionSetEntry::frames`]
/// (`expressions/<actor_key>/<mood>-<1..3>.png`).
#[must_use]
pub fn expression_frame_relative_path(
    actor_key: &str,
    mood_key: &str,
    frame_number: usize,
) -> String {
    format!(
        "{EXPRESSIONS_DIRECTORY}/{actor_key}/{}",
        expression_frame_file_name(mood_key, frame_number)
    )
}

/// Reads the persisted [`ExpressionManifest`] for `actor_key`, returning `None` if invalid key,
/// absent, or unreadable.
#[must_use]
pub fn load_expression_manifest(players_dir: &Path, actor_key: &str) -> Option<ExpressionManifest> {
    if !is_valid_actor_key(actor_key) {
        return None;
    }
    let bytes = std::fs::read(actor_expressions_manifest_path(players_dir, actor_key)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Atomically writes `manifest` to `<players_dir>/expressions/<actor_key>/manifest.json`.
pub fn save_expression_manifest(
    players_dir: &Path,
    manifest: &ExpressionManifest,
) -> std::io::Result<()> {
    if !is_valid_actor_key(&manifest.actor_key) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid expression actor key",
        ));
    }
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    write_atomically(
        &actor_expressions_dir(players_dir, &manifest.actor_key),
        EXPRESSION_MANIFEST_FILE,
        &bytes,
    )
}

pub(in crate::creation::expressions) fn mark_set_status(
    manifest: &mut ExpressionManifest,
    mood_key: &str,
    tier: u8,
    status: ExpressionSetStatus,
    frames: Vec<String>,
) {
    manifest.sets.insert(
        mood_key.to_owned(),
        ExpressionSetEntry {
            key: mood_key.to_owned(),
            tier,
            status,
            frames,
        },
    );
}

pub(in crate::creation::expressions) async fn load_existing_or_npc_manifest(
    players_dir: PathBuf,
    actor_key: String,
) -> ExpressionManifest {
    let fallback_key = actor_key.clone();
    tokio::task::spawn_blocking(move || {
        load_expression_manifest(&players_dir, &actor_key).unwrap_or_else(|| {
            let revision = format!("npc-v1:{actor_key}");
            ExpressionManifest::pending(actor_key, revision)
        })
    })
    .await
    .unwrap_or_else(|_| {
        let revision = format!("npc-v1:{fallback_key}");
        ExpressionManifest::pending(fallback_key, revision)
    })
}

pub(in crate::creation::expressions) async fn load_or_init_manifest(
    players_dir: PathBuf,
    actor_key: String,
    portrait_revision: String,
) -> ExpressionManifest {
    let fallback_key = actor_key.clone();
    let fallback_rev = portrait_revision.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(mut existing) = load_expression_manifest(&players_dir, &actor_key)
            && existing.portrait_revision == portrait_revision
        {
            // Ensure all 14 canonical keys exist even if loaded from an older partial manifest.
            existing.ensure_canonical_sets();
            existing.recompute_completion();
            return existing;
        }
        ExpressionManifest::pending(actor_key, portrait_revision)
    })
    .await
    .unwrap_or_else(|_| ExpressionManifest::pending(fallback_key, fallback_rev))
}

pub(in crate::creation::expressions) async fn save_manifest_async(
    players_dir: PathBuf,
    manifest: ExpressionManifest,
) {
    let actor_key = manifest.actor_key.clone();
    let saved = tokio::task::spawn_blocking(move || {
        save_expression_manifest(&players_dir, &manifest)
    })
    .await;
    match saved {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            df_observe::record_audit_line(
                "HERO_EXPRESSIONS",
                format!(
                    "HERO_EXPRESSIONS manifest_save_failed actor={actor_key} cause={}",
                    error.kind()
                ),
            );
        }
        Err(_) => {
            df_observe::record_audit_line(
                "HERO_EXPRESSIONS",
                format!(
                    "HERO_EXPRESSIONS manifest_save_failed actor={actor_key} cause=task_stopped"
                ),
            );
        }
    }
}
