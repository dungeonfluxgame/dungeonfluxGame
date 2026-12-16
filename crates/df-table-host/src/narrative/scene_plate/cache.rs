//! Deterministic cache keys, safe media stem generation, cached plate discovery, and instant
//! backtrack restoration.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use df_playground::fixture::PlateKind;
use df_playground::scene::{ImageSlot, SceneChange};

use super::policy::{PAINTING_SCENE_TITLE, UPDATING_SCENE_TITLE};
use super::render::clear_plate_indicator_if_matching;
use super::sam_regions::{layout_covers_npcs, quiet_anchored_bubbles_changes};
use super::slot::PlateSlot;
use crate::locate::{LAYOUT_DIRECTORY, check_picture_name};
use crate::media_library::media_directory;
use crate::narrative::story_spine::WorldClock;
use crate::state::AppState;

static NEXT_PLATE_ORDINAL: AtomicU64 = AtomicU64::new(1);

pub(super) fn is_existing_media_picture(media_dir: &Path, picture: &str) -> bool {
    check_picture_name(picture).is_ok() && media_dir.join(picture).is_file()
}

fn is_safe_session_tag(tag: &str) -> bool {
    tag.chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

fn next_ordinal_and_epoch() -> (u64, u64) {
    let ordinal = NEXT_PLATE_ORDINAL.fetch_add(1, Ordering::Relaxed);
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    (ordinal, epoch_secs)
}

/// Normalizes a freeform location, POV, or lighting token into a lowercase ASCII cache segment.
fn normalize_cache_token(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

/// Derives a deterministic lighting-band token from [`WorldClock`] (`period` + optional weather)
/// so time-of-day or weather shifts invalidate cached
/// [`super::policy::SceneVisualStrategy::Composition`] background plates while pure dialogue turns
/// share the same key.
#[must_use]
pub(in crate::narrative) fn lighting_band_from_clock(clock: Option<&WorldClock>) -> String {
    let Some(clock) = clock else {
        return "default".to_owned();
    };
    let period = clock.period.key();
    let weather = normalize_cache_token(&clock.weather);
    if weather.is_empty() {
        period.to_owned()
    } else {
        format!("{period}-{weather}")
    }
}

/// Deterministic cache key (`location_key + pov_id + lighting_band`) shared across multi-POV
/// [`super::policy::SceneVisualStrategy::Composition`] background plates so dialogue/speaker turns
/// never trigger redundant background regeneration.
#[must_use]
pub(in crate::narrative) fn background_plate_cache_key(
    location_key: &str,
    pov_id: Option<&str>,
    lighting_band: Option<&str>,
) -> String {
    let loc = normalize_cache_token(location_key);
    let loc_part = if loc.is_empty() {
        "unknown"
    } else {
        loc.as_str()
    };
    let pov = pov_id.map(normalize_cache_token).unwrap_or_default();
    let pov_part = if pov.is_empty() {
        "default"
    } else {
        pov.as_str()
    };
    let light = lighting_band.map(normalize_cache_token).unwrap_or_default();
    let light_part = if light.is_empty() {
        "default"
    } else {
        light.as_str()
    };
    format!("{loc_part}::{pov_part}::{light_part}")
}

pub(in crate::narrative) fn next_plate_media_name(
    app: &AppState,
    place_id: &str,
    kind: &str,
) -> String {
    let (ordinal, epoch_secs) = next_ordinal_and_epoch();
    let prefix = app
        .session_tag()
        .filter(|tag| is_safe_session_tag(tag))
        .map(|tag| format!("{tag}-"))
        .unwrap_or_default();
    let clean_kind: String = kind
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(12)
        .collect();
    let slug = crate::world::atlas::plate_place_slug(place_id);
    format!("plate-{prefix}{clean_kind}-{slug}-{epoch_secs}-{ordinal}")
}

/// Safe unique media stem (`inset-<sid>-<place>-<epoch>-<ord>`) for one fast `1:1` living
/// storyboard beat inset panel (`ImageGenerator::start` stores it as `<stem>.png`).
pub(super) fn next_inset_media_name(app: &AppState, place_id: &str) -> String {
    let (ordinal, epoch_secs) = next_ordinal_and_epoch();
    let sid = app
        .session_tag()
        .filter(|tag| !tag.is_empty() && is_safe_session_tag(tag))
        .unwrap_or("session");
    let slug = crate::world::atlas::plate_place_slug(place_id);
    format!("inset-{sid}-{slug}-{epoch_secs}-{ordinal}")
}

/// Builds a plain safe filename (`npc-portrait-<session_tag>-<npc_slug>`) for a cached NPC
/// headshot portrait (`ALPHA-113`).
pub(super) fn npc_portrait_media_name(app: &AppState, npc_slug: &str) -> String {
    let raw_tag = app
        .session_tag()
        .filter(|tag| !tag.is_empty() && is_safe_session_tag(tag))
        .unwrap_or("session");
    let tag: String = raw_tag.chars().take(24).collect();
    let clean_slug: String = npc_slug
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let slug_part = if clean_slug.is_empty() {
        "npc"
    } else {
        clean_slug.as_str()
    };
    format!("npc-portrait-{tag}-{slug_part}")
}

/// Checks whether a cached plate file exists on disk and its stored SAM3 `<media>.layout.json`
/// already covers every currently present NPC (`ALPHA-094`).
pub(in crate::narrative) async fn cached_plate_covers_npcs(
    app: &AppState,
    media: &str,
    present_npcs: &[String],
) -> bool {
    let files = app.playground().files();
    let media_dir = media_directory(files);
    if !is_existing_media_picture(&media_dir, media)
        || crate::world::atlas::is_legacy_colliding_plate_name(media)
    {
        return false;
    }
    if present_npcs.iter().all(|name| name.trim().is_empty()) {
        return true;
    }
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let media_for_task = media.to_owned();
    let layout = tokio::task::spawn_blocking(move || {
        crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
    })
    .await
    .ok()
    .flatten();
    layout_covers_npcs(layout.as_ref(), present_npcs)
}

/// Looks up a previously rendered, on-disk cached plate matching the opening location/biome
/// (`atlas.current_node().cached_plate`, or the newest `plate-*.png` in `media_dir` whose
/// filename matches the opening place slug) so `open_opening_scene` never leaves the moonlit
/// indoor lobby hall (`tv-lobby-hall.png`) visible during an outdoor or mismatched opening
/// narration (`#15`).
pub(in crate::narrative) fn find_cached_opening_plate(
    media_dir: &Path,
    atlas: &crate::world::atlas::WorldAtlas,
    place_id: &str,
    place_name: &str,
) -> Option<String> {
    if let Some(cached) = atlas
        .current_node()
        .and_then(|node| node.cached_plate.as_ref())
        && cached.media != crate::narrative::OPENING_BACKDROP
        && is_existing_media_picture(media_dir, &cached.media)
    {
        return Some(cached.media.clone());
    }

    let mut slugs: Vec<String> = Vec::new();
    for candidate in [place_id, place_name] {
        let slug = crate::world::atlas::plate_place_slug(candidate);
        if !slug.is_empty() && slug != "scene" && !slugs.contains(&slug) {
            slugs.push(slug);
        }
    }
    if slugs.is_empty() {
        return None;
    }

    let entries = std::fs::read_dir(media_dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("plate-") || !name.ends_with(".png") {
            continue;
        }
        if name == crate::narrative::OPENING_BACKDROP || check_picture_name(name).is_err() {
            continue;
        }
        let matches_slug = slugs.iter().any(|slug| name.contains(&format!("-{slug}-")));
        if !matches_slug {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best
            .as_ref()
            .is_none_or(|(best_time, _)| modified > *best_time)
        {
            best = Some((modified, name.to_owned()));
        }
    }
    best.map(|(_, name)| name)
}

/// Immediately restores a clean cached scene plate and its stored SAM3 `<media>.layout.json` on
/// backtrack (`<100ms`, `$0`, Living Atlas Phase 1B). Returns `false` if the cached PNG is not on
/// disk or cannot be applied so the caller can fall back to rendering.
pub(in crate::narrative) async fn restore_cached_plate(
    app: &Arc<AppState>,
    plate_slot: &Arc<PlateSlot>,
    place_id: &str,
    location: &str,
    media: &str,
) -> bool {
    let files = app.playground().files();
    let media_dir = media_directory(files);
    if !is_existing_media_picture(&media_dir, media)
        || !crate::world::atlas::plate_media_matches_place(media, place_id)
    {
        return false;
    }

    // Abort any prior location's in-flight render or SAM3 scan so it cannot overwrite the restore.
    let prior_indicator = plate_slot.active_indicator_text();
    plate_slot.stop_plate_tasks();
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let media_for_task = media.to_owned();
    let layout = tokio::task::spawn_blocking(move || {
        crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
    })
    .await
    .ok()
    .flatten();
    let has_layout = layout.is_some();

    let mut changes = quiet_anchored_bubbles_changes(app, &[], &[]);
    changes.push(SceneChange::Image {
        slot: ImageSlot::TvBackdrop,
        media: media.to_owned(),
        caption: None,
        rotation_degrees: 0,
        slide: None,
        layout: layout.clone(),
        plate: PlateKind::Room,
    });
    if crate::playground::apply_scene_changes(app, changes)
        .await
        .is_err()
    {
        return false;
    }

    plate_slot.seed_restored(location.to_owned(), media.to_owned(), layout);
    clear_plate_indicator_if_matching(app, PAINTING_SCENE_TITLE).await;
    clear_plate_indicator_if_matching(app, UPDATING_SCENE_TITLE).await;
    if let Some(title) = prior_indicator
        && title != PAINTING_SCENE_TITLE
        && title != UPDATING_SCENE_TITLE
    {
        clear_plate_indicator_if_matching(app, &title).await;
    }
    if has_layout && !place_id.is_empty() {
        let _ = app
            .narrative()
            .with_atlas_mut(|atlas| atlas.set_plate_has_layout(place_id, true));
    }
    app.record_line_and_echo(format!(
        "NARRATIVE scene_plate_restored place_id={place_id} media={media} layout={has_layout}"
    ));
    app.record_line_and_echo(format!(
        "NARRATIVE scene_plate_ready kind=cached strategy=cached media={media} count=0 \
         location={location:?}"
    ));
    true
}
