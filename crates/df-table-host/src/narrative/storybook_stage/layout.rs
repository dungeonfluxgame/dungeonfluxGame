//! Deterministic storybook pose resolution, cutout PNG transparency validation, and two-shot /
//! ensemble / crowd screen-slot layout computation (with optional Lua composition override).

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::UNIX_EPOCH;

use df_roleplay_script::{StageActorInput, StageComposeInput, StageFigureOutput};

use super::disguise::is_actor_disguised;
use super::types::{
    HERO_STAGE_MAX_X, HERO_STAGE_MIN_X, LISTENER_BASE_Z_INDEX, LISTENER_STAGE_SCALE,
    LISTENER_STAGE_Y, NPC_STAGE_MAX_X, NPC_STAGE_MIN_X, SINGLE_ACTOR_CENTER_X,
    SPEAKER_BASE_Z_INDEX, SPEAKER_STAGE_SCALE, SPEAKER_STAGE_Y, StageSide, StagedActorInput,
    StagedFigurePlacement, StorybookStagePlan, clamp_stage_percent, normalize_facing,
    normalize_scale_pct, normalize_stage_layer, resolve_figure_scale,
};
use crate::creation::expressions::{
    EXPRESSION_TALKING_KEY, ExpressionManifest, ExpressionSetStatus, load_expression_manifest,
};
use crate::narrative::lua_runtime::RoleplayLuaRuntime;
use crate::state::AppState;

const MAX_Z_INDEX_OFFSET: u16 = 30;

/// Crowd-staging thresholds and depth-layer defaults (`V-ART04`) so 4–8+ NPCs spread evenly
/// across the full available stage width with staggered foreground/background depth instead of
/// stacking shoulder-to-shoulder on one edge.
const CROWD_NPC_THRESHOLD: usize = 4;
const CROWD_MAX_FG_NPCS: usize = 3;
const CROWD_HERO_MIN_X: f32 = 14.0;
const CROWD_HERO_MAX_X: f32 = 28.0;
const CROWD_HERO_SINGLE_X: f32 = 16.0;
const CROWD_SPEAKER_X: f32 = 54.0;
const CROWD_SPEAKER_NO_HERO_X: f32 = 50.0;
const CROWD_FG_NPC_MIN_X: f32 = 46.0;
const CROWD_FG_NPC_MAX_X: f32 = 88.0;
const CROWD_FG_OTHER_MIN_X: f32 = 74.0;
const CROWD_FG_OTHER_MAX_X: f32 = 88.0;
const CROWD_FG_OTHER_SINGLE_X: f32 = 80.0;
const CROWD_BG_NPC_MIN_X: f32 = 36.0;
const CROWD_BG_NPC_MAX_X: f32 = 84.0;
const CROWD_BG_NO_HERO_MIN_X: f32 = 18.0;
const BACKGROUND_STAGE_Y: f32 = 66.0;
const BACKGROUND_STAGE_SCALE: f32 = 0.64;
const BACKGROUND_BASE_Z_INDEX: u16 = 1;

const TRANSPARENT_CORNERS_CACHE_MAX_ENTRIES: usize = 512;

type TransparentCornersCache = HashMap<PathBuf, (u64, u128, bool)>;

static TRANSPARENT_CORNERS_CACHE: OnceLock<Mutex<TransparentCornersCache>> = OnceLock::new();

fn transparent_corners_cache() -> &'static Mutex<TransparentCornersCache> {
    TRANSPARENT_CORNERS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn file_cache_fingerprint(path: &Path) -> Option<(u64, u128)> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let file_len = metadata.len();
    let modified_nanos = metadata
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    Some((file_len, modified_nanos))
}

fn decode_has_transparent_corners(path: &Path) -> bool {
    const CORNER_ALPHA_MAX: u8 = 32;
    const MAX_PNG_BYTES: usize = 64 * 1024 * 1024;

    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    let info_color = reader.info().color_type;
    let has_trns = reader.info().trns.is_some();
    if matches!(info_color, png::ColorType::Rgb | png::ColorType::Grayscale) && !has_trns {
        return false;
    }
    let Some(buf_size) = reader.output_buffer_size() else {
        return false;
    };
    if buf_size == 0 || buf_size > MAX_PNG_BYTES {
        return false;
    }
    let mut buf = vec![0u8; buf_size];
    let Ok(frame) = reader.next_frame(&mut buf) else {
        return false;
    };
    let w = frame.width as usize;
    let h = frame.height as usize;
    if w == 0 || h == 0 {
        return false;
    }
    let (bpp, alpha_offset) = match frame.color_type {
        png::ColorType::Rgba => (4usize, 3usize),
        png::ColorType::GrayscaleAlpha => (2usize, 1usize),
        _ => return false,
    };
    let sample_alpha = |x: usize, y: usize| -> u8 {
        buf.get((y * w + x) * bpp + alpha_offset)
            .copied()
            .unwrap_or(255)
    };
    let tl = sample_alpha(0, 0) < CORNER_ALPHA_MAX;
    let tr = sample_alpha(w - 1, 0) < CORNER_ALPHA_MAX;
    let bl = sample_alpha(0, h - 1) < CORNER_ALPHA_MAX;
    let br = sample_alpha(w - 1, h - 1) < CORNER_ALPHA_MAX;
    let transparent_count = usize::from(tl) + usize::from(tr) + usize::from(bl) + usize::from(br);
    tl && tr && transparent_count >= 3
}

fn insert_bounded_cache_entry(
    cache: &mut TransparentCornersCache,
    path: PathBuf,
    entry: (u64, u128, bool),
) {
    if cache.len() >= TRANSPARENT_CORNERS_CACHE_MAX_ENTRIES && !cache.contains_key(&path) {
        cache.clear();
    }
    cache.insert(path, entry);
}

fn has_transparent_corners_cached(path: &Path, file_len: u64, modified_nanos: u128) -> bool {
    {
        let guard = transparent_corners_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(&(cached_len, cached_mtime, cached_result)) = guard.get(path)
            && cached_len == file_len
            && cached_mtime == modified_nanos
        {
            return cached_result;
        }
    }

    let result = decode_has_transparent_corners(path);

    let mut guard = transparent_corners_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    insert_bounded_cache_entry(
        &mut guard,
        path.to_path_buf(),
        (file_len, modified_nanos, result),
    );
    result
}

/// Fast PNG corner-alpha sanity check rejecting any opaque studio-backdrop PNG so no rectangular
/// non-cutout image can ever be staged as a full-body cutout figure.
///
/// Returns `true` only when the PNG carries an alpha channel and both top corners plus at least
/// 3 of the 4 image corners are transparent (`alpha < 32`). Results are cached per path keyed by
/// `(file_len, modified_nanos)` in a bounded cache so repeated stage syncs skip redundant decodes.
#[must_use]
pub(crate) fn has_transparent_corners(path: &Path) -> bool {
    let Some((file_len, modified_nanos)) = file_cache_fingerprint(path) else {
        return false;
    };
    has_transparent_corners_cached(path, file_len, modified_nanos)
}

/// Filters a candidate sprite path against `media_dir`: if the file exists on disk and fails
/// [`has_transparent_corners`], returns `None` so an opaque backdrop PNG is never staged.
#[must_use]
pub(super) fn filter_transparent_sprite(
    media_dir: &Path,
    picture: Option<String>,
) -> Option<String> {
    filter_transparent_sprite_str(media_dir, picture.as_deref())
}

#[must_use]
pub(super) fn filter_transparent_sprite_str(
    media_dir: &Path,
    picture: Option<&str>,
) -> Option<String> {
    let name = picture?.trim();
    if name.is_empty() {
        return None;
    }
    let candidate = media_dir.join(name);
    if let Some((file_len, modified_nanos)) = file_cache_fingerprint(&candidate)
        && !has_transparent_corners_cached(&candidate, file_len, modified_nanos)
    {
        return None;
    }
    Some(name.to_owned())
}

/// Loads each distinct actor's [`ExpressionManifest`] from `players_dir` once into a lookup map so
/// a single stage-sync pass never re-reads the same JSON files multiple times.
#[must_use]
pub(super) fn load_expression_manifests(
    players_dir: &Path,
    actors: &[StagedActorInput],
) -> BTreeMap<String, Option<ExpressionManifest>> {
    let mut manifests = BTreeMap::new();
    for actor in actors {
        manifests
            .entry(actor.actor_key.clone())
            .or_insert_with(|| load_expression_manifest(players_dir, &actor.actor_key));
    }
    manifests
}

/// Pure helper resolving one actor's pose frame from an optional in-memory [`ExpressionManifest`],
/// falling back cleanly to `actor.fallback_picture` when no ready pose is available.
#[must_use]
pub(crate) fn resolve_actor_pose_from_manifest(
    manifest: Option<&ExpressionManifest>,
    actor: &StagedActorInput,
) -> Option<String> {
    if let Some(frame) = manifest.and_then(|entry| {
        entry.resolve_pose(&actor.dominant_emotion, actor.speaking, actor.speech_beat)
    }) {
        return Some(frame.to_owned());
    }
    actor
        .fallback_picture
        .as_deref()
        .map(str::trim)
        .filter(|picture| !picture.is_empty())
        .map(ToOwned::to_owned)
}

/// Deterministically resolves poses and balanced storybook screen placements for all staged actors
/// at `(location_id, pov_id)`, loading each actor's [`ExpressionManifest`] from `players_dir`.
#[must_use]
pub(crate) fn resolve_storybook_stage(
    players_dir: &Path,
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
) -> StorybookStagePlan {
    let manifests = load_expression_manifests(players_dir, actors);
    resolve_storybook_stage_with_manifests(location_id, pov_id, actors, &manifests)
}

#[must_use]
pub(super) fn resolve_storybook_stage_with_manifests(
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
    manifests: &BTreeMap<String, Option<ExpressionManifest>>,
) -> StorybookStagePlan {
    let hero_count = actors.iter().filter(|actor| actor.is_party_hero).count();
    let npc_count = actors.len().saturating_sub(hero_count);
    let single_actor = actors.len() == 1;
    let crowd_mode = npc_count >= CROWD_NPC_THRESHOLD;
    let speaking_npc_idx = actors
        .iter()
        .position(|actor| !actor.is_party_hero && actor.speaking);

    // Resolve each actor's effective depth layer (`"foreground"` vs `"background"`):
    // - Party heroes and any actively speaking NPC are ALWAYS promoted to `"foreground"`.
    // - In large NPC crowds (`>= 4` NPCs), cap foreground NPCs at `CROWD_MAX_FG_NPCS` (always
    //   preserving the active speaker) and stagger excess crowd NPCs into `"background"` so
    //   figures never stack shoulder-to-shoulder on one edge.
    let mut effective_layers: Vec<&'static str> = Vec::with_capacity(actors.len());
    let mut assigned_fg_npcs = usize::from(speaking_npc_idx.is_some());
    for (idx, actor) in actors.iter().enumerate() {
        if actor.is_party_hero || actor.speaking {
            effective_layers.push("foreground");
        } else if actor.layer.eq_ignore_ascii_case("background") {
            effective_layers.push("background");
        } else if crowd_mode {
            if Some(idx) == speaking_npc_idx {
                effective_layers.push("foreground");
            } else if assigned_fg_npcs < CROWD_MAX_FG_NPCS {
                assigned_fg_npcs = assigned_fg_npcs.saturating_add(1);
                effective_layers.push("foreground");
            } else {
                effective_layers.push("background");
            }
        } else {
            effective_layers.push("foreground");
        }
    }

    let fg_npc_count = actors
        .iter()
        .enumerate()
        .filter(|(idx, actor)| !actor.is_party_hero && effective_layers[*idx] == "foreground")
        .count();
    let fg_other_npc_count = fg_npc_count.saturating_sub(usize::from(speaking_npc_idx.is_some()));
    let bg_npc_count = actors
        .iter()
        .enumerate()
        .filter(|(idx, actor)| !actor.is_party_hero && effective_layers[*idx] == "background")
        .count();

    let mut hero_slot = 0_usize;
    let mut fg_npc_slot = 0_usize;
    let mut fg_other_npc_slot = 0_usize;
    let mut bg_npc_slot = 0_usize;
    let mut figures = Vec::with_capacity(actors.len());

    for (order_idx, actor) in actors.iter().enumerate() {
        let manifest = manifests
            .get(actor.actor_key.as_str())
            .and_then(Option::as_ref);
        let picture = resolve_actor_pose_from_manifest(manifest, actor);
        let layer = effective_layers[order_idx];

        let (side, x_percent) = if single_actor {
            (StageSide::Center, SINGLE_ACTOR_CENTER_X)
        } else if actor.is_party_hero {
            let x = if crowd_mode {
                if hero_count == 1 {
                    CROWD_HERO_SINGLE_X
                } else {
                    distribute_slot(hero_slot, hero_count, CROWD_HERO_MIN_X, CROWD_HERO_MAX_X)
                }
            } else {
                distribute_slot(hero_slot, hero_count, HERO_STAGE_MIN_X, HERO_STAGE_MAX_X)
            };
            hero_slot = hero_slot.saturating_add(1);
            (StageSide::Left, x)
        } else if layer == "background" {
            let bg_min = if hero_count > 0 {
                CROWD_BG_NPC_MIN_X
            } else {
                CROWD_BG_NO_HERO_MIN_X
            };
            let x = distribute_slot(bg_npc_slot, bg_npc_count, bg_min, CROWD_BG_NPC_MAX_X);
            bg_npc_slot = bg_npc_slot.saturating_add(1);
            (StageSide::Right, x)
        } else if crowd_mode && speaking_npc_idx.is_some() {
            let x = if actor.speaking {
                if hero_count > 0 {
                    CROWD_SPEAKER_X
                } else {
                    CROWD_SPEAKER_NO_HERO_X
                }
            } else {
                let slot_x = if fg_other_npc_count <= 1 {
                    CROWD_FG_OTHER_SINGLE_X
                } else {
                    distribute_slot(
                        fg_other_npc_slot,
                        fg_other_npc_count,
                        CROWD_FG_OTHER_MIN_X,
                        CROWD_FG_OTHER_MAX_X,
                    )
                };
                fg_other_npc_slot = fg_other_npc_slot.saturating_add(1);
                slot_x
            };
            (StageSide::Right, x)
        } else if crowd_mode {
            let fg_min = if hero_count > 0 {
                CROWD_FG_NPC_MIN_X
            } else {
                CROWD_BG_NO_HERO_MIN_X
            };
            let x = distribute_slot(fg_npc_slot, fg_npc_count, fg_min, CROWD_FG_NPC_MAX_X);
            fg_npc_slot = fg_npc_slot.saturating_add(1);
            (StageSide::Right, x)
        } else {
            let x = distribute_slot(fg_npc_slot, fg_npc_count, NPC_STAGE_MIN_X, NPC_STAGE_MAX_X);
            fg_npc_slot = fg_npc_slot.saturating_add(1);
            (StageSide::Right, x)
        };

        let scale_pct = normalize_scale_pct(actor.scale_pct);
        let (y_percent, base_scale, base_z) = if layer == "background" {
            (
                BACKGROUND_STAGE_Y,
                BACKGROUND_STAGE_SCALE,
                BACKGROUND_BASE_Z_INDEX,
            )
        } else if actor.speaking {
            (SPEAKER_STAGE_Y, SPEAKER_STAGE_SCALE, SPEAKER_BASE_Z_INDEX)
        } else {
            (
                LISTENER_STAGE_Y,
                LISTENER_STAGE_SCALE,
                LISTENER_BASE_Z_INDEX,
            )
        };
        let scale = base_scale * (f32::from(scale_pct) / 100.0);
        let z_offset = u16::try_from(order_idx)
            .unwrap_or(MAX_Z_INDEX_OFFSET)
            .min(MAX_Z_INDEX_OFFSET);
        let z_index = if layer == "background" {
            BACKGROUND_BASE_Z_INDEX
        } else {
            base_z.saturating_add(z_offset)
        };

        figures.push(StagedFigurePlacement {
            actor_key: actor.actor_key.clone(),
            display_name: actor.display_name.clone(),
            picture,
            mood: actor.dominant_emotion.trim().to_ascii_lowercase(),
            speaking: actor.speaking,
            facing: side.facing_key(),
            x_percent,
            y_percent,
            scale,
            scale_pct,
            z_index,
            layer: layer.to_owned(),
            player_label: actor.player_label.clone(),
            disguised: is_actor_disguised(&actor.actor_key),
        });
    }

    StorybookStagePlan {
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        figures,
    }
}

fn resolve_lua_figure_picture(
    manifest: Option<&ExpressionManifest>,
    mood_key: &str,
    use_talking: bool,
    frame_index: usize,
    fallback_picture: Option<&str>,
) -> Option<String> {
    if let Some(entry) = manifest {
        if use_talking
            && let Some(talking_set) = entry.sets.get(EXPRESSION_TALKING_KEY)
            && talking_set.status == ExpressionSetStatus::Ready
            && !talking_set.frames.is_empty()
        {
            return Some(talking_set.frames[frame_index % talking_set.frames.len()].clone());
        }
        let normalized = mood_key.trim().to_ascii_lowercase();
        if !normalized.is_empty()
            && let Some(mood_set) = entry.sets.get(&normalized)
            && mood_set.status == ExpressionSetStatus::Ready
            && !mood_set.frames.is_empty()
        {
            return Some(mood_set.frames[frame_index % mood_set.frames.len()].clone());
        }
        if let Some(frame) = entry.resolve_pose(&normalized, use_talking, frame_index) {
            return Some(frame.to_owned());
        }
    }
    fallback_picture
        .map(str::trim)
        .filter(|picture| !picture.is_empty())
        .map(ToOwned::to_owned)
}

fn map_lua_figure_to_placement(
    figure: StageFigureOutput,
    manifest: Option<&ExpressionManifest>,
    fallback_picture: Option<&str>,
    scale_pct: u16,
    player_label: Option<String>,
) -> StagedFigurePlacement {
    let picture = resolve_lua_figure_picture(
        manifest,
        &figure.mood_key,
        figure.use_talking,
        figure.frame_index,
        fallback_picture,
    );
    let normalized_scale_pct = normalize_scale_pct(scale_pct);
    let scale = if figure.scale.is_finite() && figure.scale > 0.0 {
        figure.scale
    } else {
        resolve_figure_scale(figure.scale, figure.speaking, normalized_scale_pct)
    };
    let disguised = is_actor_disguised(&figure.actor_key);
    StagedFigurePlacement {
        actor_key: figure.actor_key,
        display_name: figure.display_name,
        picture,
        mood: figure.mood_key.trim().to_ascii_lowercase(),
        speaking: figure.speaking,
        facing: normalize_facing(&figure.facing),
        x_percent: clamp_stage_percent(figure.x_percent, SINGLE_ACTOR_CENTER_X),
        y_percent: clamp_stage_percent(figure.y_percent, LISTENER_STAGE_Y),
        scale,
        scale_pct: normalized_scale_pct,
        z_index: figure.z_index,
        layer: normalize_stage_layer(&figure.layer),
        player_label,
        disguised,
    }
}

/// Resolves the storybook stage using [`RoleplayLuaRuntime::compose_storybook_stage`] when Lua is
/// active, cleanly falling back to [`resolve_storybook_stage`] if Lua is disabled or errors.
#[must_use]
pub(crate) fn resolve_storybook_stage_with_lua(
    players_dir: &Path,
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
    lua_runtime: &RoleplayLuaRuntime,
    app: Option<&AppState>,
) -> StorybookStagePlan {
    let manifests = load_expression_manifests(players_dir, actors);
    resolve_storybook_stage_with_lua_and_manifests(
        location_id,
        pov_id,
        actors,
        &manifests,
        lua_runtime,
        app,
    )
}

#[must_use]
pub(super) fn resolve_storybook_stage_with_lua_and_manifests(
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
    manifests: &BTreeMap<String, Option<ExpressionManifest>>,
    lua_runtime: &RoleplayLuaRuntime,
    app: Option<&AppState>,
) -> StorybookStagePlan {
    let mut fallbacks: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut actor_meta: BTreeMap<&str, (u16, Option<String>)> = BTreeMap::new();
    let mut lua_actors = Vec::with_capacity(actors.len());
    let time_of_day_period = app.map(|state| {
        state
            .narrative()
            .spine_snapshot()
            .world_clock
            .period
            .key()
            .to_owned()
    });

    for actor in actors {
        let manifest = manifests
            .get(actor.actor_key.as_str())
            .and_then(Option::as_ref);
        let (ready_emotions, has_talking_frames) = manifest.map_or_else(
            || (Vec::new(), false),
            |entry| {
                let ready = entry
                    .sets
                    .iter()
                    .filter(|(key, set)| {
                        key.as_str() != EXPRESSION_TALKING_KEY
                            && set.status == ExpressionSetStatus::Ready
                            && !set.frames.is_empty()
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                let talking = entry.sets.get(EXPRESSION_TALKING_KEY).is_some_and(|set| {
                    set.status == ExpressionSetStatus::Ready && !set.frames.is_empty()
                });
                (ready, talking)
            },
        );
        lua_actors.push(StageActorInput {
            actor_key: actor.actor_key.clone(),
            display_name: actor.display_name.clone(),
            dominant_emotion: actor.dominant_emotion.clone(),
            speaking: actor.speaking,
            speech_beat: actor.speech_beat,
            is_party_hero: actor.is_party_hero,
            ready_emotions,
            has_talking_frames,
            fallback_picture: actor.fallback_picture.clone(),
            layer: actor.layer.clone(),
            damage_state: actor.damage_state.clone(),
            species: None,
            height_inches: None,
            scale_pct: Some(actor.scale_pct),
            time_of_day_period: time_of_day_period.clone(),
            player_label: actor.player_label.clone(),
        });
        fallbacks.insert(actor.actor_key.as_str(), actor.fallback_picture.as_deref());
        actor_meta.insert(
            actor.actor_key.as_str(),
            (
                normalize_scale_pct(actor.scale_pct),
                actor.player_label.clone(),
            ),
        );
    }

    let stage_input = StageComposeInput {
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        actors: lua_actors,
    };

    let Some(output) = lua_runtime.compose_storybook_stage(app, &stage_input) else {
        return resolve_storybook_stage_with_manifests(location_id, pov_id, actors, manifests);
    };

    let figures = output
        .figures
        .into_iter()
        .map(|figure| {
            let manifest = manifests
                .get(figure.actor_key.as_str())
                .and_then(Option::as_ref);
            let fallback = fallbacks.get(figure.actor_key.as_str()).copied().flatten();
            let (scale_pct, player_label) = actor_meta
                .get(figure.actor_key.as_str())
                .cloned()
                .unwrap_or((100, None));
            map_lua_figure_to_placement(figure, manifest, fallback, scale_pct, player_label)
        })
        .collect();

    let resolved_location = if output.location_id.trim().is_empty() {
        location_id.to_owned()
    } else {
        output.location_id
    };
    let resolved_pov = if output.pov_id.trim().is_empty() {
        pov_id.to_owned()
    } else {
        output.pov_id
    };

    StorybookStagePlan {
        location_id: resolved_location,
        pov_id: resolved_pov,
        figures,
    }
}

/// Evenly distributes `slot_index` across `[min_x, max_x]`, centering a single member at the
/// midpoint of the band.
#[must_use]
fn distribute_slot(slot_index: usize, count: usize, min_x: f32, max_x: f32) -> f32 {
    if count <= 1 {
        return f32::midpoint(min_x, max_x);
    }
    let last_slot = count.saturating_sub(1);
    let clamped_index = slot_index.min(last_slot);
    let numerator = f32::from(u16::try_from(clamped_index).unwrap_or(u16::MAX));
    let denominator = f32::from(u16::try_from(last_slot).unwrap_or(u16::MAX));
    min_x + (max_x - min_x) * (numerator / denominator)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::{
        TRANSPARENT_CORNERS_CACHE_MAX_ENTRIES, has_transparent_corners, insert_bounded_cache_entry,
    };

    fn write_rgba_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
        let file = std::fs::File::create(path).expect("create test PNG");
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("write PNG header");
        writer.write_image_data(rgba).expect("write PNG data");
    }

    #[test]
    fn transparent_corners_cache_invalidates_when_file_changes() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let sprite_path = temp.path().join("sprite.png");

        let opaque_rgba = vec![180u8, 160, 140, 255].repeat(8 * 8);
        write_rgba_png(&sprite_path, 8, 8, &opaque_rgba);
        assert!(!has_transparent_corners(&sprite_path));
        assert!(!has_transparent_corners(&sprite_path));

        // Replace with a different-size transparent cutout so file_len changes immediately.
        let mut cutout_rgba = vec![0u8; 12 * 12 * 4];
        for y in 3..9 {
            for x in 3..9 {
                let idx = (y * 12 + x) * 4;
                cutout_rgba[idx..idx + 4].copy_from_slice(&[120, 90, 70, 255]);
            }
        }
        write_rgba_png(&sprite_path, 12, 12, &cutout_rgba);
        assert!(has_transparent_corners(&sprite_path));
    }

    #[test]
    fn transparent_corners_cache_evicts_when_over_limit() {
        let mut cache = HashMap::new();
        for idx in 0..TRANSPARENT_CORNERS_CACHE_MAX_ENTRIES {
            insert_bounded_cache_entry(
                &mut cache,
                PathBuf::from(format!("p-{idx}.png")),
                (1, 1, true),
            );
        }
        assert_eq!(cache.len(), TRANSPARENT_CORNERS_CACHE_MAX_ENTRIES);

        insert_bounded_cache_entry(&mut cache, PathBuf::from("overflow.png"), (2, 2, false));
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get(&PathBuf::from("overflow.png")),
            Some(&(2, 2, false))
        );
    }
}
