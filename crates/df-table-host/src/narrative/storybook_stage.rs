//! Deterministic Storybook Stage composition & expression pose resolver (Phase 4B).
//!
//! Resolves each staged actor's active full-body pose from their persisted [`ExpressionManifest`]
//! (cycling `"talking"` frames across `speech_beat` while speaking, otherwise selecting the
//! server-authoritative `dominant_emotion` with Tier-2 -> Tier-1 fallback, and finally falling
//! back to `fallback_picture`) and computes balanced storybook two-shot / ensemble screen slots
//! with facing, foreground speaker emphasis, and presentational `fields` matching
//! `df-playground/src/figure.rs`.
//!
//! Pure server-side stage composition: never performs string/keyword gameplay decisions and never
//! panics on external or incomplete inputs.

#![allow(
    dead_code,
    reason = "Phase 4B storybook stage resolver for stage-sync and tests"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use base64::Engine as _;
use df_knowledge::memory::EmotionalTone;
use df_playground::fixture::PlateKind;
use df_playground::look::wire::ControlValue;
use df_playground::scene::{ImageSlot, SceneChange};
use df_roleplay_script::{
    DirectorHookInput, DirectorHookKind, RoleplayActorView, RoleplayClockView, RoleplayCommand,
    RoleplayEvent, RoleplayHostSnapshot, RoleplayLocationView, StageActorInput, StageComposeInput,
    StageFigureOutput, UiStyleRule, UiSurface,
};
use df_scene_layout::{
    FULL_PERMILLE, PictureBinding, RegionGeometry, SceneLayout, SceneRegion, region_id,
};
use df_table::canvas::CanvasEffect;
use df_table::element::{
    CANVAS_HEIGHT_UNITS, CANVAS_WIDTH_UNITS, ElementId, FieldName, FieldValue, KindName, Position,
};
use df_table::field_type::FieldType;
use df_table::kind::{FieldDefinition, KindDefinition, KindRegistry};
use serde_json::Value;

use super::lua_runtime::{RoleplayLuaRuntime, UiCrudRequest};
use super::prewarm::{PrewarmPlateKey, lighting_band_for_location, lookahead_lighting_bands};
use super::story_spine::{LocationLightingMode, StorySpineState};
use crate::creation::expressions::{
    EXPRESSION_TALKING_KEY, ExpressionManifest, ExpressionSetStatus, hero_actor_key,
    load_expression_manifest,
};
use crate::media_library::media_directory;
use crate::state::AppState;

/// Prefix shared by every storybook stage figure element placed on the live [`Canvas`].
pub(crate) const STORYBOOK_ELEMENT_PREFIX: &str = "sb_";

const MAX_STORYBOOK_ELEMENT_ID_LEN: usize = 128;

/// Horizontal left-side stage band for party heroes (`18%..=42%`).
pub(crate) const HERO_STAGE_MIN_X: f32 = 18.0;
pub(crate) const HERO_STAGE_MAX_X: f32 = 42.0;

/// Horizontal right-side stage band for NPCs (`58%..=82%`).
pub(crate) const NPC_STAGE_MIN_X: f32 = 58.0;
pub(crate) const NPC_STAGE_MAX_X: f32 = 82.0;

/// Horizontal center slot when only a single actor is staged.
pub(crate) const SINGLE_ACTOR_CENTER_X: f32 = 50.0;

/// Grounded vertical baselines (`y_percent`) for listeners and active speakers, leaving clean
/// bottom viewport margin so nameplates sit below character feet without clipping (`V-ART01`).
pub(crate) const LISTENER_STAGE_Y: f32 = 79.0;
pub(crate) const SPEAKER_STAGE_Y: f32 = 80.0;

/// Subtle scale emphasis separating the active TTS speaker from listening figures.
pub(crate) const SPEAKER_STAGE_SCALE: f32 = 1.06;
pub(crate) const LISTENER_STAGE_SCALE: f32 = 0.96;

/// Base z-index bands guaranteeing active speakers always render in front of listeners.
pub(crate) const LISTENER_BASE_Z_INDEX: u16 = 10;
pub(crate) const SPEAKER_BASE_Z_INDEX: u16 = 50;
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

/// Horizontal staging side determining which direction a storybook figure faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageSide {
    Left,
    Center,
    Right,
}

impl StageSide {
    /// Returns the presentational `"facing"` field value expected by `df-playground/src/figure.rs`.
    /// Left- and center-staged figures face `"right"`; right-staged figures face `"left"`.
    #[must_use]
    pub(crate) const fn facing_key(&self) -> &'static str {
        match self {
            Self::Left | Self::Center => "right",
            Self::Right => "left",
        }
    }
}

/// Server-authoritative per-actor input to [`resolve_storybook_stage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StagedActorInput {
    pub(crate) actor_key: String,
    pub(crate) display_name: String,
    pub(crate) dominant_emotion: String,
    pub(crate) speaking: bool,
    pub(crate) speech_beat: usize,
    pub(crate) fallback_picture: Option<String>,
    pub(crate) is_party_hero: bool,
    pub(crate) layer: String,
    pub(crate) damage_state: String,
    /// Relative character height scale percentage (`50..=120`, where a 6'0" Medium humanoid is
    /// `100`, a 3'5" Gnome is `64`, and a 7'0" Goliath is `108`).
    pub(crate) scale_pct: u16,
    /// Optional subtle persistent nameplate label identifying which player controls this hero.
    pub(crate) player_label: Option<String>,
}

/// Process-wide registry of actor keys currently under an active visual disguise effect (e.g.
/// `Disguise Self`), allowing callers such as `turn_loop.rs` to toggle the TV arcane shimmer
/// indicator without coupling directly to stage internals (`V41`, `V46`).
static DISGUISED_ACTORS: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();

fn disguised_actor_registry() -> &'static Mutex<BTreeSet<String>> {
    DISGUISED_ACTORS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Marks or clears `actor_key` as visually disguised on the live TV storybook stage (`V41`, `V46`).
pub(crate) fn set_actor_disguised(actor_key: &str, disguised: bool) {
    let normalized = actor_key.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return;
    }
    let mut guard = disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if disguised {
        guard.insert(normalized);
    } else {
        guard.remove(&normalized);
    }
}

/// Returns `true` when `actor_key` is currently marked as visually disguised (`V41`, `V46`).
#[must_use]
pub(crate) fn is_actor_disguised(actor_key: &str) -> bool {
    let normalized = actor_key.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&normalized)
}

/// Clears all tracked actor disguise overrides (e.g. on session reset).
pub(crate) fn clear_disguised_actors() {
    disguised_actor_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Pure presentational helper checking whether a server-authored `visual_condition` tag describes
/// an active disguise/illusion appearance (`V41`, `V46`).
#[must_use]
pub(crate) fn visual_condition_indicates_disguise(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    lower.contains("disguis") || lower.contains("illusion") || lower.contains("glamour")
}

/// Resolved presentational placement and pose for a single actor on the storybook stage.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StagedFigurePlacement {
    pub(crate) actor_key: String,
    pub(crate) display_name: String,
    pub(crate) picture: Option<String>,
    pub(crate) mood: String,
    pub(crate) speaking: bool,
    pub(crate) facing: &'static str,
    pub(crate) x_percent: f32,
    pub(crate) y_percent: f32,
    pub(crate) scale: f32,
    pub(crate) scale_pct: u16,
    pub(crate) z_index: u16,
    pub(crate) layer: String,
    pub(crate) player_label: Option<String>,
    pub(crate) disguised: bool,
}

impl StagedFigurePlacement {
    /// Emits the presentational `fields` map (`"mood"`, `"speaking"`, `"facing"`, `"scale"`,
    /// `"height_pct"`, `"disguised"`, and optional `"player_label"`) consumed by
    /// `df-playground/src/figure.rs` and the live TV stage.
    #[must_use]
    pub(crate) fn fields_map(&self) -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("facing".to_owned(), Value::String(self.facing.to_owned()));
        fields.insert("mood".to_owned(), Value::String(self.mood.clone()));
        fields.insert("speaking".to_owned(), Value::Bool(self.speaking));
        fields.insert("scale".to_owned(), Value::from(self.scale_pct));
        fields.insert("height_pct".to_owned(), Value::from(self.scale_pct));
        fields.insert("disguised".to_owned(), Value::Bool(self.disguised));
        if let Some(label) = self
            .player_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fields.insert("player_label".to_owned(), Value::String(label.to_owned()));
        }
        fields
    }
}

/// Fast PNG corner-alpha sanity check rejecting any opaque studio-backdrop PNG so no rectangular
/// non-cutout image can ever be staged as a full-body cutout figure.
///
/// Returns `true` only when the PNG carries an alpha channel and both top corners plus at least
/// 3 of the 4 image corners are transparent (`alpha < 32`).
#[must_use]
pub(crate) fn has_transparent_corners(path: &Path) -> bool {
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

/// Filters a candidate sprite path against `media_dir`: if the file exists on disk and fails
/// [`has_transparent_corners`], returns `None` so an opaque backdrop PNG is never staged.
#[must_use]
fn filter_transparent_sprite(media_dir: &Path, picture: Option<String>) -> Option<String> {
    let name = picture?.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let candidate = media_dir.join(&name);
    if candidate.is_file() && !has_transparent_corners(&candidate) {
        return None;
    }
    Some(name)
}

/// Computes a character's relative height scale percentage (`55..=115`, where a 6'0" / 72 in
/// Medium humanoid is `100`) from optional `look.values.height` (inches) and `species`.
#[must_use]
pub(crate) fn compute_character_scale_pct(species: &str, height_inches: Option<u32>) -> u16 {
    if let Some(inches) = height_inches.filter(|&h| (24..=120).contains(&h)) {
        return match inches {
            0..=35 => 58,
            36..=46 => {
                // Small species (3'0"–3'10", e.g. 3'5" / 41 in Gnome -> 66%, 3'0" -> 62%, 3'10" -> 70%).
                let pct = 62 + ((inches - 36) * 8 + 5) / 10;
                pct.clamp(62, 70) as u16
            }
            47..=65 => {
                // Short-to-medium (e.g. Dwarf 4'4"–4'10" -> 76%–86%).
                let pct = 71 + ((inches - 47) * 28 + 9) / 18;
                pct.clamp(71, 99) as u16
            }
            66..=74 => 100,
            75..=96 => {
                // Tall / Large-framed (e.g. 7'0" / 84 in Goliath -> 108%).
                let pct = 101 + ((inches - 75) * 11 + 10) / 21;
                pct.clamp(101, 112) as u16
            }
            _ => 115,
        };
    }

    match species.trim().to_ascii_lowercase().as_str() {
        "gnome" | "halfling" | "kobold" | "goblin" | "fairy" => 64,
        "dwarf" => 80,
        "goliath" | "firbolg" | "bugbear" | "minotaur" | "centaur" => 108,
        "dragonborn" | "orc" | "half-orc" => 104,
        _ => 100,
    }
}

#[must_use]
fn normalize_scale_pct(raw: u16) -> u16 {
    if raw == 0 {
        100
    } else {
        raw.clamp(50, 120)
    }
}

/// Complete deterministic storybook stage layout for a location and camera POV.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StorybookStagePlan {
    pub(crate) location_id: String,
    pub(crate) pov_id: String,
    pub(crate) figures: Vec<StagedFigurePlacement>,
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
        let manifest = load_expression_manifest(players_dir, &actor.actor_key);
        let picture = resolve_actor_pose_from_manifest(manifest.as_ref(), actor);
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
    let facing = if figure.facing.trim().eq_ignore_ascii_case("left") {
        "left"
    } else {
        "right"
    };
    let x_percent = if figure.x_percent.is_finite() {
        figure.x_percent.clamp(0.0, 100.0)
    } else {
        SINGLE_ACTOR_CENTER_X
    };
    let y_percent = if figure.y_percent.is_finite() {
        figure.y_percent.clamp(0.0, 100.0)
    } else {
        LISTENER_STAGE_Y
    };
    let normalized_scale_pct = normalize_scale_pct(scale_pct);
    let base_scale = if figure.scale.is_finite() && figure.scale > 0.0 {
        figure.scale
    } else if figure.speaking {
        SPEAKER_STAGE_SCALE
    } else {
        LISTENER_STAGE_SCALE
    };
    let scale = base_scale * (f32::from(normalized_scale_pct) / 100.0);
    let disguised = is_actor_disguised(&figure.actor_key);
    StagedFigurePlacement {
        actor_key: figure.actor_key,
        display_name: figure.display_name,
        picture,
        mood: figure.mood_key.trim().to_ascii_lowercase(),
        speaking: figure.speaking,
        facing,
        x_percent,
        y_percent,
        scale,
        scale_pct: normalized_scale_pct,
        z_index: figure.z_index,
        layer: if figure.layer.eq_ignore_ascii_case("background") {
            "background".to_owned()
        } else {
            "foreground".to_owned()
        },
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
    let mut manifests: BTreeMap<&str, Option<ExpressionManifest>> = BTreeMap::new();
    let mut fallbacks: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut actor_meta: BTreeMap<&str, (u16, Option<String>)> = BTreeMap::new();
    let mut lua_actors = Vec::with_capacity(actors.len());

    for actor in actors {
        let manifest = load_expression_manifest(players_dir, &actor.actor_key);
        let (ready_emotions, has_talking_frames) = manifest.as_ref().map_or_else(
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
        });
        manifests.insert(actor.actor_key.as_str(), manifest);
        fallbacks.insert(actor.actor_key.as_str(), actor.fallback_picture.as_deref());
        actor_meta.insert(
            actor.actor_key.as_str(),
            (normalize_scale_pct(actor.scale_pct), actor.player_label.clone()),
        );
    }

    let stage_input = StageComposeInput {
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        actors: lua_actors,
    };

    let Some(output) = lua_runtime.compose_storybook_stage(app, &stage_input) else {
        return resolve_storybook_stage(players_dir, location_id, pov_id, actors);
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

/// Converts a stage `(x_percent, y_percent)` pair (`0.0..=100.0`) into canvas units bounded on the
/// live `100.0 x 56.25` canvas (`CANVAS_WIDTH_UNITS x CANVAS_HEIGHT_UNITS`).
#[must_use]
pub(crate) fn stage_percent_to_canvas_position(x_percent: f32, y_percent: f32) -> Position {
    let x_pct = if x_percent.is_finite() {
        x_percent.clamp(0.0, 100.0)
    } else {
        SINGLE_ACTOR_CENTER_X
    };
    let y_pct = if y_percent.is_finite() {
        y_percent.clamp(0.0, 100.0)
    } else {
        LISTENER_STAGE_Y
    };
    Position::new(
        (x_pct / 100.0) * CANVAS_WIDTH_UNITS,
        (y_pct / 100.0) * CANVAS_HEIGHT_UNITS,
    )
}

/// Builds a valid, deterministic `sb_*` [`ElementId`] for `actor_key`.
#[must_use]
pub(crate) fn storybook_element_id(actor_key: &str) -> Option<ElementId> {
    let mut sanitized = String::with_capacity(
        STORYBOOK_ELEMENT_PREFIX
            .len()
            .saturating_add(actor_key.len())
            .min(MAX_STORYBOOK_ELEMENT_ID_LEN),
    );
    sanitized.push_str(STORYBOOK_ELEMENT_PREFIX);
    for ch in actor_key.trim().chars() {
        if sanitized.len() >= MAX_STORYBOOK_ELEMENT_ID_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if matches!(lower, 'a'..='z' | '0'..='9' | '_' | '-') {
            sanitized.push(lower);
        } else {
            sanitized.push('_');
        }
    }
    if sanitized.len() == STORYBOOK_ELEMENT_PREFIX.len() {
        sanitized.push_str("actor");
    }
    ElementId::new(&sanitized).ok()
}

/// Picks the registered portrait/figure [`KindDefinition`] on `registry`: prefers `"avatar"` when
/// registered with a `"portrait"` field, otherwise selects the first registered kind declaring a
/// `"portrait"` field. Returns `None` on bare registries without a portrait kind.
#[must_use]
fn select_figure_kind(registry: &KindRegistry) -> Option<KindDefinition> {
    let portrait_field = FieldName::new("portrait").ok()?;
    if let Ok(avatar_kind) = KindName::new("avatar")
        && let Some(def) = registry.get(&avatar_kind)
        && def.field(&portrait_field).is_some()
    {
        return Some(def.clone());
    }
    registry
        .iter()
        .find(|def| def.field(&portrait_field).is_some())
        .cloned()
}

fn field_value_for_text(field: &FieldDefinition, raw: &str) -> Option<FieldValue> {
    let cleaned: String = raw.trim().chars().filter(|ch| !ch.is_control()).collect();
    match &field.field_type {
        FieldType::Text { maximum_length } => {
            let truncated: String = cleaned.chars().take(*maximum_length).collect();
            if field.required && truncated.is_empty() {
                return None;
            }
            let value = FieldValue::Text(truncated);
            field.field_type.check(&value).ok()?;
            Some(value)
        }
        FieldType::Choice { choices } => {
            let matched = choices
                .iter()
                .find(|choice| choice.eq_ignore_ascii_case(&cleaned))?;
            let value = FieldValue::Text(matched.clone());
            field.field_type.check(&value).ok()?;
            Some(value)
        }
        FieldType::Number { .. } | FieldType::Flag | FieldType::Color => None,
    }
}

fn field_value_for_bool(field: &FieldDefinition, flag: bool) -> Option<FieldValue> {
    match &field.field_type {
        FieldType::Flag => Some(FieldValue::Flag(flag)),
        FieldType::Text { .. } | FieldType::Choice { .. } => {
            field_value_for_text(field, if flag { "true" } else { "false" })
        }
        FieldType::Number { .. } | FieldType::Color => None,
    }
}

fn field_value_for_number(field: &FieldDefinition, raw: f64) -> Option<FieldValue> {
    if !raw.is_finite() {
        return None;
    }
    match &field.field_type {
        FieldType::Number { minimum, maximum } => {
            let clamped = raw.clamp(*minimum, *maximum);
            let value = FieldValue::Number(clamped);
            field.field_type.check(&value).ok()?;
            Some(value)
        }
        FieldType::Text { .. } | FieldType::Choice { .. } => {
            field_value_for_text(field, &format!("{raw:.0}"))
        }
        FieldType::Flag | FieldType::Color => None,
    }
}

/// Reads `config.show_stage_nameplates` directly from the live [`RoleplayLuaRuntime`] VM
/// (default `false`), falling back to reading `config.lua` only when the VM is inactive, so
/// stage nameplates stay completely OFF unless explicitly enabled via live-editable Lua config.
#[must_use]
pub(crate) fn show_stage_nameplates_enabled(lua_runtime: &RoleplayLuaRuntime) -> bool {
    if let Some(enabled) = lua_runtime.show_stage_nameplates(None) {
        return enabled;
    }
    let status = lua_runtime.status();
    let scripts_dir = status.scripts_dir.trim();
    if scripts_dir.is_empty() {
        return false;
    }
    let config_path = Path::new(scripts_dir).join("config.lua");
    let Ok(contents) = std::fs::read_to_string(&config_path) else {
        return false;
    };
    parse_show_stage_nameplates_lua(&contents)
}

#[must_use]
fn parse_show_stage_nameplates_lua(source: &str) -> bool {
    let mut enabled = false;
    for raw_line in source.lines() {
        let code = raw_line.split("--").next().unwrap_or("").trim();
        let Some((lhs, rhs)) = code.split_once('=') else {
            continue;
        };
        let key = lhs.trim();
        if key == "M.show_stage_nameplates" || key == "show_stage_nameplates" {
            let value = rhs.trim().trim_end_matches([',', ';']).trim();
            enabled = value == "true";
        }
    }
    enabled
}

fn build_figure_fields(
    kind: &KindDefinition,
    placement: &StagedFigurePlacement,
    effective_picture: Option<&str>,
    show_nameplates: bool,
) -> BTreeMap<FieldName, FieldValue> {
    let mut fields = BTreeMap::new();

    if let Some(label_name) = kind
        .label_field
        .clone()
        .or_else(|| FieldName::new("name").ok())
        && let Some(label_def) = kind.field(&label_name)
        && (show_nameplates || label_def.required)
    {
        let label_text = placement
            .player_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if placement.display_name.trim().is_empty() {
                    placement.actor_key.as_str()
                } else {
                    placement.display_name.as_str()
                }
            });
        if let Some(value) = field_value_for_text(label_def, label_text) {
            fields.insert(label_name, value);
        }
    }

    if let Some(picture) = effective_picture
        && let Ok(portrait_name) = FieldName::new("portrait")
        && let Some(portrait_def) = kind.field(&portrait_name)
        && let Some(value) = field_value_for_text(portrait_def, picture)
    {
        fields.insert(portrait_name, value);
    }

    if !placement.mood.is_empty()
        && let Ok(mood_name) = FieldName::new("mood")
        && let Some(mood_def) = kind.field(&mood_name)
    {
        let mood_token = if placement.layer.eq_ignore_ascii_case("background") {
            format!("bg-{}", placement.mood)
        } else {
            placement.mood.clone()
        };
        if let Some(value) = field_value_for_text(mood_def, &mood_token) {
            fields.insert(mood_name, value);
        }
    }

    if let Ok(speaking_name) = FieldName::new("speaking")
        && let Some(speaking_def) = kind.field(&speaking_name)
        && let Some(value) = field_value_for_bool(speaking_def, placement.speaking)
    {
        fields.insert(speaking_name, value);
    }

    if let Ok(facing_name) = FieldName::new("facing")
        && let Some(facing_def) = kind.field(&facing_name)
        && let Some(value) = field_value_for_text(facing_def, placement.facing)
    {
        fields.insert(facing_name, value);
    }

    let scale_pct = f64::from(normalize_scale_pct(placement.scale_pct));
    if let Ok(scale_name) = FieldName::new("scale")
        && let Some(scale_def) = kind.field(&scale_name)
        && let Some(value) = field_value_for_number(scale_def, scale_pct)
    {
        fields.insert(scale_name, value);
    }

    if let Ok(height_name) = FieldName::new("height_pct")
        && let Some(height_def) = kind.field(&height_name)
        && let Some(value) = field_value_for_number(height_def, scale_pct)
    {
        fields.insert(height_name, value);
    }

    if show_nameplates
        && let Some(player_label) = placement
            .player_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && let Ok(pl_name) = FieldName::new("player_label")
        && let Some(pl_def) = kind.field(&pl_name)
        && let Some(value) = field_value_for_text(pl_def, player_label)
    {
        fields.insert(pl_name, value);
    }

    if let Ok(disguised_name) = FieldName::new("disguised")
        && let Some(disguised_def) = kind.field(&disguised_name)
        && let Some(value) = field_value_for_bool(disguised_def, placement.disguised)
    {
        fields.insert(disguised_name, value);
    }

    fields
}

/// Projects `plan.figures` onto `app`'s live [`Canvas`] using the registered portrait/figure kind,
/// updating positions and presentational fields (`portrait`, `mood`, `speaking`, `facing`) and
/// despawning stale `sb_*` storybook figures that are no longer in `plan.figures`.
///
/// Degrades cleanly as a no-op (without panicking) if `app`'s canvas has no portrait figure kind
/// registered.
pub(crate) async fn sync_storybook_stage_to_canvas(app: &Arc<AppState>, plan: &StorybookStagePlan) {
    let lua_runtime = app.narrative().lua_runtime();
    let show_nameplates = show_stage_nameplates_enabled(lua_runtime.as_ref());
    let media_dir = media_directory(app.playground().files());
    let mut sanitized_figures: Vec<StagedFigurePlacement> = Vec::with_capacity(plan.figures.len());
    for placement in &plan.figures {
        let mut clean = placement.clone();
        clean.picture = filter_transparent_sprite(&media_dir, clean.picture.take());
        if !show_nameplates {
            clean.player_label = None;
        }
        sanitized_figures.push(clean);
    }

    let (changed, despawned_ids) = {
        let mut canvas = app.canvas();
        let Some(kind_def) = select_figure_kind(canvas.registry()) else {
            return;
        };

        let mut desired_ids = BTreeSet::new();
        let mut any_changed = false;

        for placement in &sanitized_figures {
            let Some(element_id) = storybook_element_id(&placement.actor_key) else {
                continue;
            };
            if !desired_ids.insert(element_id.clone()) {
                continue;
            }
            let position =
                stage_percent_to_canvas_position(placement.x_percent, placement.y_percent);
            let fields = build_figure_fields(
                &kind_def,
                placement,
                placement.picture.as_deref(),
                show_nameplates,
            );

            if let Some(existing) = canvas.element(&element_id) {
                if existing.kind == kind_def.name {
                    if (existing.position.x - position.x).abs() > f32::EPSILON
                        || (existing.position.y - position.y).abs() > f32::EPSILON
                    {
                        if canvas
                            .apply(
                                CanvasEffect::Move {
                                    id: element_id.clone(),
                                    position,
                                },
                                app.sink(),
                            )
                            .is_ok()
                        {
                            any_changed = true;
                        }
                    }
                    for (field_name, value) in fields {
                        if existing.fields.get(&field_name) != Some(&value)
                            && canvas
                                .apply(
                                    CanvasEffect::Set {
                                        id: element_id.clone(),
                                        field: field_name,
                                        value,
                                    },
                                    app.sink(),
                                )
                                .is_ok()
                        {
                            any_changed = true;
                        }
                    }
                } else {
                    let _ = canvas.apply(
                        CanvasEffect::Despawn {
                            id: element_id.clone(),
                        },
                        app.sink(),
                    );
                    if canvas
                        .apply(
                            CanvasEffect::Spawn {
                                id: element_id,
                                kind: kind_def.name.clone(),
                                position,
                                fields,
                            },
                            app.sink(),
                        )
                        .is_ok()
                    {
                        any_changed = true;
                    }
                }
            } else if canvas
                .apply(
                    CanvasEffect::Spawn {
                        id: element_id,
                        kind: kind_def.name.clone(),
                        position,
                        fields,
                    },
                    app.sink(),
                )
                .is_ok()
            {
                any_changed = true;
            }
        }

        let stale_ids: Vec<ElementId> = canvas
            .elements()
            .filter(|element| {
                element.id.as_str().starts_with(STORYBOOK_ELEMENT_PREFIX)
                    && !desired_ids.contains(&element.id)
            })
            .map(|element| element.id)
            .collect();
        let mut despawned_ids = Vec::with_capacity(stale_ids.len());
        for stale_id in stale_ids {
            let stale_key = stale_id.as_str().to_owned();
            if canvas
                .apply(CanvasEffect::Despawn { id: stale_id }, app.sink())
                .is_ok()
            {
                any_changed = true;
                despawned_ids.push(stale_key);
            }
        }

        (any_changed, despawned_ids)
    };

    // Purge per-figure TV CSS rules for any departed/stale `sb_*` figures (`V-ART03`) and sync
    // nameplate visibility (`config.show_stage_nameplates`, default OFF) + legible silhouette
    // placeholder rules (`V-ART01`).
    for stale_key in &despawned_ids {
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: format!("sb_scale_{stale_key}"),
        });
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: format!("sb_disguise_{stale_key}"),
        });
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: format!("sb_disguise_badge_{stale_key}"),
        });
    }

    // Reserve clean bottom viewport margin (`7.5%`).
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::SetCssVar {
        name: "--stage-fg-bottom".to_owned(),
        value: "7.5%".to_owned(),
    });
    if show_nameplates {
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: "sb_nameplate_visibility".to_owned(),
        });
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
            id: "sb_nameplate_clearance".to_owned(),
            surface: UiSurface::Tv,
            selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:has(.figure-portrait) .figure-label"
                .to_owned(),
            declarations: BTreeMap::from([
                ("top".to_owned(), "auto !important".to_owned()),
                ("bottom".to_owned(), "-2.6cqw !important".to_owned()),
                ("z-index".to_owned(), "6 !important".to_owned()),
                ("pointer-events".to_owned(), "none".to_owned()),
            ]),
        }));
    } else {
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: "sb_nameplate_clearance".to_owned(),
        });
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
            id: "sb_placeholder_label".to_owned(),
        });
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
            id: "sb_nameplate_visibility".to_owned(),
            surface: UiSurface::Tv,
            selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"] .figure-label".to_owned(),
            declarations: BTreeMap::from([("display".to_owned(), "none !important".to_owned())]),
        }));
    }

    // Render staged figures awaiting cutout art as a clean, legible character silhouette card
    // with an `"Art loading…"` badge and visible nameplate instead of a bare glowing orb
    // (`V-ART01`).
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
        id: "sb_placeholder_silhouette".to_owned(),
        surface: UiSurface::Tv,
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))"
            .to_owned(),
        declarations: BTreeMap::from([
            ("width".to_owned(), "14% !important".to_owned()),
            ("height".to_owned(), "42% !important".to_owned()),
            ("top".to_owned(), "auto !important".to_owned()),
            ("bottom".to_owned(), "var(--stage-fg-bottom, 7.5%) !important".to_owned()),
            ("border-radius".to_owned(), "1.1cqw 1.1cqw 0.6cqw 0.6cqw !important".to_owned()),
            ("border".to_owned(), "1px solid rgba(228, 186, 108, 0.42) !important".to_owned()),
            (
                "background".to_owned(),
                "linear-gradient(180deg, rgba(16, 22, 38, 0.72) 0%, rgba(10, 14, 26, 0.86) 100%) !important"
                    .to_owned(),
            ),
            (
                "box-shadow".to_owned(),
                "0 0.8cqw 2.2cqw rgba(0, 0, 0, 0.62), inset 0 0 1.4cqw rgba(228, 186, 108, 0.14) !important"
                    .to_owned(),
            ),
            ("animation".to_owned(), "none !important".to_owned()),
        ]),
    }));
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
        id: "sb_placeholder_silhouette_icon".to_owned(),
        surface: UiSurface::Tv,
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))::before"
            .to_owned(),
        declarations: BTreeMap::from([
            ("content".to_owned(), "\"\" !important".to_owned()),
            ("position".to_owned(), "absolute !important".to_owned()),
            ("left".to_owned(), "50% !important".to_owned()),
            ("bottom".to_owned(), "10% !important".to_owned()),
            ("width".to_owned(), "76% !important".to_owned()),
            ("height".to_owned(), "78% !important".to_owned()),
            ("transform".to_owned(), "translateX(-50%) !important".to_owned()),
            ("border-radius".to_owned(), "0 !important".to_owned()),
            ("filter".to_owned(), "none !important".to_owned()),
            ("mix-blend-mode".to_owned(), "normal !important".to_owned()),
            ("animation".to_owned(), "none !important".to_owned()),
            (
                "background".to_owned(),
                "url(\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 120 180'%3E%3Ccircle cx='60' cy='42' r='22' fill='%23d8c39a' fill-opacity='0.74'/%3E%3Cpath d='M22 168 C22 114 36 82 60 82 C84 82 98 114 98 168 Z' fill='%23d8c39a' fill-opacity='0.64'/%3E%3C/svg%3E\") center bottom / contain no-repeat !important"
                    .to_owned(),
            ),
        ]),
    }));
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
        id: "sb_placeholder_status_badge".to_owned(),
        surface: UiSurface::Tv,
        selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait))::after"
            .to_owned(),
        declarations: BTreeMap::from([
            ("content".to_owned(), "\"Art loading…\" !important".to_owned()),
            ("position".to_owned(), "absolute !important".to_owned()),
            ("left".to_owned(), "50% !important".to_owned()),
            ("top".to_owned(), "0.7cqw !important".to_owned()),
            ("bottom".to_owned(), "auto !important".to_owned()),
            ("width".to_owned(), "auto !important".to_owned()),
            ("height".to_owned(), "auto !important".to_owned()),
            ("padding".to_owned(), "0.18cqw 0.65cqw !important".to_owned()),
            ("transform".to_owned(), "translateX(-50%) !important".to_owned()),
            ("border-radius".to_owned(), "999px !important".to_owned()),
            ("background".to_owned(), "rgba(10, 14, 24, 0.86) !important".to_owned()),
            ("border".to_owned(), "1px solid rgba(228, 186, 108, 0.38) !important".to_owned()),
            ("color".to_owned(), "rgba(244, 226, 184, 0.90) !important".to_owned()),
            ("font".to_owned(), "600 0.72cqw/1.2 var(--ui-font, sans-serif) !important".to_owned()),
            ("letter-spacing".to_owned(), "0.05em !important".to_owned()),
            ("text-transform".to_owned(), "uppercase !important".to_owned()),
            ("white-space".to_owned(), "nowrap !important".to_owned()),
            ("filter".to_owned(), "none !important".to_owned()),
            ("animation".to_owned(), "none !important".to_owned()),
        ]),
    }));
    if show_nameplates {
        let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
            id: "sb_placeholder_label".to_owned(),
            surface: UiSurface::Tv,
            selector: ".tv-stage .tv-figures .figure[data-id^=\"sb_\"]:not(:has(.figure-portrait)) .figure-label"
                .to_owned(),
            declarations: BTreeMap::from([
                ("display".to_owned(), "block !important".to_owned()),
                ("top".to_owned(), "auto !important".to_owned()),
                ("bottom".to_owned(), "-2.6cqw !important".to_owned()),
                ("left".to_owned(), "50% !important".to_owned()),
                ("padding".to_owned(), "0.32cqw 1.0cqw !important".to_owned()),
                ("border-radius".to_owned(), "999px !important".to_owned()),
                ("border".to_owned(), "1px solid rgba(228, 186, 108, 0.58) !important".to_owned()),
                (
                    "background".to_owned(),
                    "linear-gradient(180deg, rgba(12, 18, 34, 0.92), rgba(6, 10, 20, 0.96)) !important"
                        .to_owned(),
                ),
                ("color".to_owned(), "#f6eedc !important".to_owned()),
                ("font".to_owned(), "600 1.05cqw/1.2 var(--pl-text, Georgia, serif) !important".to_owned()),
                ("white-space".to_owned(), "nowrap !important".to_owned()),
                ("z-index".to_owned(), "6 !important".to_owned()),
            ]),
        }));
    }

    // Sync per-figure height/width scaling, active-speaker z-order (`V-ART04`), and arcane
    // disguise shimmer + badge (`V41`, `V46`) anchored to the shared ground line.
    for placement in &sanitized_figures {
        let Some(element_id) = storybook_element_id(&placement.actor_key) else {
            continue;
        };
        let style_id = format!("sb_scale_{}", element_id.as_str());
        let scale_pct = normalize_scale_pct(placement.scale_pct);
        let is_bg = placement.layer.eq_ignore_ascii_case("background");
        let needs_scale = scale_pct != 100 && !is_bg;
        let needs_speaker_z = placement.speaking && !is_bg;
        if needs_scale || needs_speaker_z {
            let mut declarations = BTreeMap::new();
            if needs_scale {
                let ratio = f32::from(scale_pct) / 100.0;
                declarations.insert(
                    "width".to_owned(),
                    format!("calc(var(--stage-fg-width) * {ratio:.3}) !important"),
                );
                declarations.insert(
                    "height".to_owned(),
                    format!("calc(var(--stage-fg-height) * {ratio:.3}) !important"),
                );
                declarations.insert(
                    "bottom".to_owned(),
                    "var(--stage-fg-bottom) !important".to_owned(),
                );
            }
            if needs_speaker_z {
                declarations.insert(
                    "z-index".to_owned(),
                    "calc(var(--z-figure-fg) + 2) !important".to_owned(),
                );
            }
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
                id: style_id,
                surface: UiSurface::Tv,
                selector: format!(
                    ".tv-figures .figure[data-id=\"{}\"]:has(.figure-portrait)",
                    element_id.as_str()
                ),
                declarations,
            }));
        } else {
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle { id: style_id });
        }

        let disguise_style_id = format!("sb_disguise_{}", element_id.as_str());
        let disguise_badge_id = format!("sb_disguise_badge_{}", element_id.as_str());
        if placement.disguised {
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
                id: disguise_style_id,
                surface: UiSurface::Tv,
                selector: format!(
                    ".tv-stage .tv-figures .figure[data-id=\"{}\"]:has(.figure-portrait) .figure-portrait",
                    element_id.as_str()
                ),
                declarations: BTreeMap::from([(
                    "filter".to_owned(),
                    "var(--df-figure-filter, var(--stage-light-filter)) hue-rotate(24deg) saturate(1.18) drop-shadow(0 0 0.75cqw rgba(146, 118, 255, 0.72)) drop-shadow(0 0 1.6cqw rgba(96, 188, 255, 0.42)) !important"
                        .to_owned(),
                )]),
            }));
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::CreateStyle(UiStyleRule {
                id: disguise_badge_id,
                surface: UiSurface::Tv,
                selector: format!(
                    ".tv-stage .tv-figures .figure[data-id=\"{}\"]:has(.figure-portrait)::before",
                    element_id.as_str()
                ),
                declarations: BTreeMap::from([
                    ("content".to_owned(), "\"✦ Disguised\" !important".to_owned()),
                    ("position".to_owned(), "absolute !important".to_owned()),
                    ("left".to_owned(), "50% !important".to_owned()),
                    ("top".to_owned(), "-2.2cqw !important".to_owned()),
                    ("transform".to_owned(), "translateX(-50%) !important".to_owned()),
                    ("padding".to_owned(), "0.22cqw 0.75cqw !important".to_owned()),
                    ("border-radius".to_owned(), "999px !important".to_owned()),
                    ("border".to_owned(), "1px solid rgba(178, 152, 255, 0.78) !important".to_owned()),
                    (
                        "background".to_owned(),
                        "linear-gradient(180deg, rgba(38, 24, 76, 0.90), rgba(20, 14, 46, 0.95)) !important"
                            .to_owned(),
                    ),
                    ("color".to_owned(), "#efe8ff !important".to_owned()),
                    ("font".to_owned(), "600 0.85cqw/1.2 var(--ui-font, sans-serif) !important".to_owned()),
                    ("letter-spacing".to_owned(), "0.05em !important".to_owned()),
                    ("text-transform".to_owned(), "uppercase !important".to_owned()),
                    ("white-space".to_owned(), "nowrap !important".to_owned()),
                    (
                        "box-shadow".to_owned(),
                        "0 0.3cqw 1.0cqw rgba(0, 0, 0, 0.6), 0 0 0.9cqw rgba(146, 118, 255, 0.55) !important"
                            .to_owned(),
                    ),
                    ("z-index".to_owned(), "7 !important".to_owned()),
                    ("pointer-events".to_owned(), "none !important".to_owned()),
                ]),
            }));
        } else {
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
                id: disguise_style_id,
            });
            let _ = lua_runtime.apply_ui_crud(UiCrudRequest::DeleteStyle {
                id: disguise_badge_id,
            });
        }
    }

    if changed {
        app.announce_change();
    }

    sync_storybook_sam_layout(app, &sanitized_figures).await;

    app.record_line(format!(
        "NARRATIVE storybook_stage_synced location={} pov={} figures={}",
        plan.location_id,
        plan.pov_id,
        sanitized_figures.len(),
    ));
}

/// Model tag identifying synthetic SAM-style silhouette layouts derived from staged storybook
/// cutout figures (so newly rendered composition plates preserve them when replacing the backdrop).
pub(crate) const STORYBOOK_SAM_MODEL: &str = "storybook-sam";

const STORYBOOK_MASK_WIDTH: u32 = 640;
const STORYBOOK_MASK_HEIGHT: u32 = 360;
const STORYBOOK_STAGE_WIDTH_PX: u32 = 1600;
const STORYBOOK_STAGE_HEIGHT_PX: u32 = 900;
const STORYBOOK_FIGURE_WIDTH_FRAC: f32 = 0.34;
const STORYBOOK_FIGURE_HEIGHT_FRAC: f32 = 0.70;
const STORYBOOK_FIGURE_BOTTOM_FRAC: f32 = 0.925;

/// Rasterizes one staged storybook figure's cutout PNG alpha channel into a full-stage `16:9`
/// SAM-style silhouette mask (`data:image/png;base64,...`) and extracts its exact tight bounding
/// box and head point in permille (`0..=1000`). Falls back to a clean silhouette box when the
/// portrait PNG is not yet on disk.
fn rasterize_figure_sam_region(
    media_dir: &Path,
    placement: &StagedFigurePlacement,
    element_id: &str,
) -> Option<SceneRegion> {
    let w = STORYBOOK_MASK_WIDTH as usize;
    let h = STORYBOOK_MASK_HEIGHT as usize;
    let wf = w as f32;
    let hf = h as f32;

    let is_bg = placement.layer.eq_ignore_ascii_case("background");
    let scale_mul = if is_bg {
        1.0
    } else {
        (f32::from(normalize_scale_pct(placement.scale_pct)) / 100.0).clamp(0.5, 1.2)
    };
    let box_w = if is_bg {
        0.22
    } else {
        STORYBOOK_FIGURE_WIDTH_FRAC * scale_mul
    } * wf;
    let box_h = if is_bg {
        0.44
    } else {
        STORYBOOK_FIGURE_HEIGHT_FRAC * scale_mul
    } * hf;
    let box_bottom = if is_bg { 0.82 } else { STORYBOOK_FIGURE_BOTTOM_FRAC } * hf;
    let box_cx = (placement.x_percent.clamp(5.0, 95.0) / 100.0) * wf;

    let mut mask_rgba = vec![0u8; w * h * 4];
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut has_pixels = false;

    if let Some(picture_name) = placement.picture.as_deref() {
        let png_path = media_dir.join(picture_name);
        if let Ok(file) = File::open(&png_path) {
            let mut decoder = png::Decoder::new(BufReader::new(file));
            decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            if let Ok(mut reader) = decoder.read_info() {
                let buf_size = reader.output_buffer_size().unwrap_or(0);
                if buf_size > 0 && buf_size <= 64 * 1024 * 1024 {
                    let mut buf = vec![0u8; buf_size];
                    if let Ok(info) = reader.next_frame(&mut buf) {
                        let src_w = info.width as usize;
                        let src_h = info.height as usize;
                        let bpp = match info.color_type {
                            png::ColorType::Rgba => 4usize,
                            png::ColorType::Rgb => 3usize,
                            png::ColorType::GrayscaleAlpha => 2usize,
                            png::ColorType::Grayscale => 1usize,
                            png::ColorType::Indexed => 0usize,
                        };
                        if src_w > 0 && src_h > 0 && bpp > 0 {
                            let scale = (box_w / src_w as f32).min(box_h / src_h as f32);
                            let draw_w = src_w as f32 * scale;
                            let draw_h = src_h as f32 * scale;
                            let draw_left = box_cx - draw_w * 0.5;
                            let draw_top = box_bottom - draw_h;

                            let x0 = (draw_left.floor() as isize).clamp(0, (w - 1) as isize) as usize;
                            let x1 = (draw_left + draw_w).ceil().clamp(0.0, wf) as usize;
                            let y0 = (draw_top.floor() as isize).clamp(0, (h - 1) as isize) as usize;
                            let y1 = (draw_top + draw_h).ceil().clamp(0.0, hf) as usize;

                            for my in y0..y1 {
                                let v = ((my as f32 + 0.5 - draw_top) / draw_h).clamp(0.0, 0.9999);
                                let sy = (v * src_h as f32) as usize;
                                for mx in x0..x1 {
                                    let u =
                                        ((mx as f32 + 0.5 - draw_left) / draw_w).clamp(0.0, 0.9999);
                                    let sx = (u * src_w as f32) as usize;
                                    let src_idx = (sy * src_w + sx) * bpp;
                                    let alpha = match bpp {
                                        4 => buf.get(src_idx + 3).copied().unwrap_or(0),
                                        2 => buf.get(src_idx + 1).copied().unwrap_or(0),
                                        _ => 255,
                                    };
                                    if alpha >= 110 {
                                        let dst = (my * w + mx) * 4;
                                        mask_rgba[dst] = 255;
                                        mask_rgba[dst + 1] = 255;
                                        mask_rgba[dst + 2] = 255;
                                        mask_rgba[dst + 3] = 255;
                                        min_x = min_x.min(mx);
                                        min_y = min_y.min(my);
                                        max_x = max_x.max(mx);
                                        max_y = max_y.max(my);
                                        has_pixels = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let (geometry, mask_uri) = if has_pixels && min_x < max_x && min_y < max_y {
        // Compute head_x as midpoint of opaque pixels in the topmost 6% of the silhouette.
        let crown_rows = ((max_y - min_y) as f32 * 0.06).ceil().max(2.0) as usize;
        let crown_end = (min_y + crown_rows).min(max_y);
        let mut head_min_x = w;
        let mut head_max_x = 0usize;
        for my in min_y..=crown_end {
            for mx in min_x..=max_x {
                if mask_rgba[(my * w + mx) * 4 + 3] > 0 {
                    head_min_x = head_min_x.min(mx);
                    head_max_x = head_max_x.max(mx);
                }
            }
        }
        let head_x_px = if head_min_x <= head_max_x {
            (head_min_x + head_max_x) / 2
        } else {
            (min_x + max_x) / 2
        };

        let to_permille_x = |px: usize| -> u16 {
            ((px as f32 / wf) * f32::from(FULL_PERMILLE))
                .round()
                .clamp(0.0, f32::from(FULL_PERMILLE)) as u16
        };
        let to_permille_y = |px: usize| -> u16 {
            ((px as f32 / hf) * f32::from(FULL_PERMILLE))
                .round()
                .clamp(0.0, f32::from(FULL_PERMILLE)) as u16
        };

        let left = to_permille_x(min_x).min(FULL_PERMILLE - 2);
        let right = to_permille_x(max_x + 1).max(left + 1).min(FULL_PERMILLE);
        let top = to_permille_y(min_y).min(FULL_PERMILLE - 2);
        let bottom = to_permille_y(max_y + 1).max(top + 1).min(FULL_PERMILLE);
        let head_x = to_permille_x(head_x_px).clamp(left, right);
        let head_y = top.clamp(top, bottom);

        let mut png_bytes = Vec::with_capacity(4096);
        let mask_uri = {
            let mut encoder = png::Encoder::new(
                &mut png_bytes,
                STORYBOOK_MASK_WIDTH,
                STORYBOOK_MASK_HEIGHT,
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            encoder
                .write_header()
                .ok()
                .and_then(|mut writer| writer.write_image_data(&mask_rgba).ok())
                .map(|()| {
                    format!(
                        "data:image/png;base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
                    )
                })
        };

        (
            RegionGeometry {
                left_permille: left,
                top_permille: top,
                right_permille: right,
                bottom_permille: bottom,
                head_x_permille: head_x,
                head_y_permille: head_y,
            },
            mask_uri,
        )
    } else {
        // Fallback box for silhouette placeholder awaiting cutout art.
        let cx = (placement.x_percent.clamp(10.0, 90.0) * 10.0).round() as u16;
        let left = cx.saturating_sub(55);
        let right = (cx + 55).min(FULL_PERMILLE);
        let top = 505u16;
        let bottom = 925u16;
        (
            RegionGeometry {
                left_permille: left,
                top_permille: top,
                right_permille: right,
                bottom_permille: bottom,
                head_x_permille: cx.clamp(left, right),
                head_y_permille: top,
            },
            None,
        )
    };

    let region = SceneRegion::new(region_id(element_id.as_bytes()), geometry, 990)
        .ok()?
        .with_label(Some(element_id.to_owned()))
        .with_display_name(Some(placement.display_name.clone()))
        .try_with_mask(mask_uri)
        .ok()?;
    Some(region)
}

/// Builds a full-stage `16:9` synthetic SAM [`SceneLayout`] covering all staged storybook figures
/// so the TV renders SAM-style glowing silhouette outlines, smooth camera zoom on speakers, and
/// anchored speech/thought bubbles above each character's head.
pub(crate) fn build_storybook_scene_layout(
    media_dir: &Path,
    backdrop_media: &str,
    figures: &[StagedFigurePlacement],
) -> Option<SceneLayout> {
    if figures.is_empty() || backdrop_media.trim().is_empty() {
        return None;
    }
    let mut regions = Vec::with_capacity(figures.len());
    for placement in figures {
        let Some(element_id) = storybook_element_id(&placement.actor_key) else {
            continue;
        };
        if let Some(region) =
            rasterize_figure_sam_region(media_dir, placement, element_id.as_str())
        {
            regions.push(region);
        }
    }
    if regions.is_empty() {
        return None;
    }
    regions.sort_by_key(|r| r.head_x_permille());
    Some(SceneLayout::new(
        PictureBinding {
            name: backdrop_media.to_owned(),
            sha256: "storybook-stage".to_owned(),
            width_px: STORYBOOK_STAGE_WIDTH_PX,
            height_px: STORYBOOK_STAGE_HEIGHT_PX,
        },
        STORYBOOK_SAM_MODEL,
        "person",
        regions,
    ))
}

/// Publishes the synthetic storybook SAM [`SceneLayout`] onto the live TV backdrop so camera zoom,
/// SAM silhouette outlines, and anchored speech/thought bubbles stay synchronized with staged
/// storybook figures. Explicitly clears stale backdrop regions when no figures remain (`V-ART03`).
async fn sync_storybook_sam_layout(app: &Arc<AppState>, figures: &[StagedFigurePlacement]) {
    let backdrop = app.playground().scene_backdrop();
    let Some(image) = backdrop.set_value() else {
        return;
    };
    let backdrop_media = image.media.clone();
    if backdrop_media.trim().is_empty() {
        return;
    }
    if figures.is_empty() {
        if image.layout.is_some() {
            let _ = crate::playground::apply_scene_change(
                app,
                SceneChange::Image {
                    slot: ImageSlot::TvBackdrop,
                    media: backdrop_media.clone(),
                    caption: None,
                    rotation_degrees: 0,
                    slide: None,
                    layout: None,
                    plate: PlateKind::Room,
                },
            )
            .await;
            app.record_line(format!(
                "NARRATIVE storybook_sam_layout regions=0 media={backdrop_media} cleared=true"
            ));
        }
        return;
    }
    let media_dir: PathBuf = media_directory(app.playground().files());
    let figures_owned = figures.to_vec();
    let media_for_task = backdrop_media.clone();
    let raster_started = std::time::Instant::now();
    let Ok(Some(layout)) = tokio::task::spawn_blocking(move || {
        build_storybook_scene_layout(&media_dir, &media_for_task, &figures_owned)
    })
    .await
    else {
        return;
    };
    let raster_ms = raster_started.elapsed().as_millis();
    let region_count = layout.regions().len();
    let _ = crate::playground::apply_scene_change(
        app,
        SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: backdrop_media.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        },
    )
    .await;
    app.record_line(format!(
        "NARRATIVE storybook_sam_layout regions={region_count} media={backdrop_media} raster_ms={raster_ms}"
    ));
}

/// Executes typed [`RoleplayCommand`] directives emitted by Lua's `director.handle_event`.
///
/// Collects all [`RoleplayCommand::StageFigure`] commands into a [`StorybookStagePlan`] and
/// projects them onto the live canvas via [`sync_storybook_stage_to_canvas`], while recording
/// concise `ROLEPLAY cmd ...` trace lines for backdrop, prewarm, clock, emotion, pacing, and
/// tempo directives.
pub(crate) async fn execute_roleplay_commands(
    app: &Arc<AppState>,
    location_id: &str,
    pov_id: &str,
    commands: &[RoleplayCommand],
) {
    let empty_disguised = BTreeSet::new();
    execute_roleplay_commands_with_actors(app, location_id, pov_id, commands, &[], &empty_disguised)
        .await;
}

async fn execute_roleplay_commands_with_actors(
    app: &Arc<AppState>,
    location_id: &str,
    pov_id: &str,
    commands: &[RoleplayCommand],
    actors: &[StagedActorInput],
    disguised_actors: &BTreeSet<String>,
) {
    let media_dir = media_directory(app.playground().files());
    let actor_meta: BTreeMap<&str, (u16, Option<String>)> = actors
        .iter()
        .map(|actor| {
            (
                actor.actor_key.as_str(),
                (normalize_scale_pct(actor.scale_pct), actor.player_label.clone()),
            )
        })
        .collect();
    let allowed_actor_keys: BTreeSet<&str> = actors
        .iter()
        .map(|actor| actor.actor_key.as_str())
        .collect();
    let mut figures = Vec::new();
    let mut effective_location = location_id.to_owned();
    let mut effective_pov = pov_id.to_owned();
    let mut saw_clear_stale = false;
    let mut keep_actor_keys_filter: Option<BTreeSet<String>> = None;

    for command in commands {
        match command {
            RoleplayCommand::StageFigure {
                actor_key,
                display_name,
                picture,
                mood,
                speaking,
                facing,
                x_percent,
                y_percent,
                scale,
                z_index,
                layer,
            } => {
                // Never stage a departed NPC that is absent from the authoritative active cast
                // (`V-ART03`).
                if !allowed_actor_keys.is_empty()
                    && !allowed_actor_keys.contains(actor_key.as_str())
                {
                    continue;
                }
                let normalized_picture = filter_transparent_sprite(&media_dir, picture.clone());
                let normalized_facing = if facing.trim().eq_ignore_ascii_case("left") {
                    "left"
                } else {
                    "right"
                };
                let clamped_x = if x_percent.is_finite() {
                    x_percent.clamp(0.0, 100.0)
                } else {
                    SINGLE_ACTOR_CENTER_X
                };
                let clamped_y = if y_percent.is_finite() {
                    y_percent.clamp(0.0, 100.0)
                } else {
                    LISTENER_STAGE_Y
                };
                let (scale_pct, player_label) = actor_meta
                    .get(actor_key.as_str())
                    .cloned()
                    .unwrap_or((100, None));
                let base_scale = if scale.is_finite() && *scale > 0.0 {
                    *scale
                } else if *speaking {
                    SPEAKER_STAGE_SCALE
                } else {
                    LISTENER_STAGE_SCALE
                };
                let clamped_scale = base_scale * (f32::from(scale_pct) / 100.0);
                let disguised = disguised_actors.contains(&actor_key.trim().to_ascii_lowercase())
                    || is_actor_disguised(actor_key);
                figures.push(StagedFigurePlacement {
                    actor_key: actor_key.clone(),
                    display_name: display_name.clone(),
                    picture: normalized_picture,
                    mood: mood.trim().to_ascii_lowercase(),
                    speaking: *speaking,
                    facing: normalized_facing,
                    x_percent: clamped_x,
                    y_percent: clamped_y,
                    scale: clamped_scale,
                    scale_pct,
                    z_index: *z_index,
                    layer: if layer.eq_ignore_ascii_case("background") {
                        "background".to_owned()
                    } else {
                        "foreground".to_owned()
                    },
                    player_label,
                    disguised,
                });
            }
            RoleplayCommand::ClearStaleFigures { keep_actor_keys } => {
                saw_clear_stale = true;
                keep_actor_keys_filter = Some(keep_actor_keys.iter().cloned().collect());
            }
            RoleplayCommand::SetBackdrop {
                location_id: cmd_loc,
                pov_id: cmd_pov,
                lighting_band,
                render_if_missing,
                strategy,
            } => {
                if !cmd_loc.trim().is_empty() {
                    effective_location.clone_from(cmd_loc);
                }
                if !cmd_pov.trim().is_empty() {
                    effective_pov.clone_from(cmd_pov);
                }
                app.record_line(format!(
                    "ROLEPLAY cmd set_backdrop location={cmd_loc} pov={cmd_pov} \
                     lighting={lighting_band} render_if_missing={render_if_missing} \
                     strategy={strategy}"
                ));
            }
            RoleplayCommand::Prewarm {
                locations,
                actors,
                bosses,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd prewarm locations={} actors={} bosses={}",
                    locations.len(),
                    actors.len(),
                    bosses.len()
                ));
            }
            RoleplayCommand::AdvanceClock { minutes } => {
                app.record_line(format!("ROLEPLAY cmd advance_clock minutes={minutes}"));
            }
            RoleplayCommand::SetEmotion {
                actor_key,
                emotion,
                reason,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd set_emotion actor={actor_key} emotion={emotion} reason={reason}"
                ));
            }
            RoleplayCommand::EmitPacing {
                force_obstacle_resolution,
                inject_world_move,
                settle_emotions,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd emit_pacing force_obstacle={force_obstacle_resolution} \
                     world_move={inject_world_move} settle_emotions={settle_emotions}"
                ));
            }
            RoleplayCommand::CueTempo {
                intensity_hint,
                lighting_hint,
                note,
            } => {
                app.record_line(format!(
                    "ROLEPLAY cmd cue_tempo intensity={} lighting={} note={}",
                    intensity_hint.as_deref().unwrap_or("none"),
                    lighting_hint.as_deref().unwrap_or("none"),
                    note.as_deref().unwrap_or("none"),
                ));
            }
            RoleplayCommand::Log { .. } => {}
        }
    }

    if let Some(keep_set) = keep_actor_keys_filter {
        figures.retain(|fig| keep_set.contains(&fig.actor_key));
    }

    if !figures.is_empty() || saw_clear_stale || !actors.is_empty() {
        let plan = StorybookStagePlan {
            location_id: effective_location,
            pov_id: effective_pov,
            figures,
        };
        sync_storybook_stage_to_canvas(app, &plan).await;
    }
}

fn build_actor_view(
    players_dir: &Path,
    media_dir: &Path,
    actor: &StagedActorInput,
    location_id: &str,
    spine: &StorySpineState,
) -> RoleplayActorView {
    let manifest = load_expression_manifest(players_dir, &actor.actor_key);
    let mut ready_emotions = Vec::new();
    let mut has_talking_frames = false;
    let mut pose_map = BTreeMap::new();

    if let Some(entry) = manifest {
        for (key, set) in entry.sets {
            if set.status != ExpressionSetStatus::Ready || set.frames.is_empty() {
                continue;
            }
            let valid_frames: Vec<String> = set
                .frames
                .into_iter()
                .filter_map(|frame| filter_transparent_sprite(media_dir, Some(frame)))
                .collect();
            if valid_frames.is_empty() {
                continue;
            }
            if key == EXPRESSION_TALKING_KEY {
                has_talking_frames = true;
            } else {
                ready_emotions.push(key.clone());
            }
            pose_map.insert(key, valid_frames);
        }
    }

    let role = if actor.is_party_hero {
        "hero".to_owned()
    } else {
        spine
            .cast_schedule
            .iter()
            .find(|entry| {
                entry.actor_id.eq_ignore_ascii_case(&actor.actor_key)
                    || entry.display_name.eq_ignore_ascii_case(&actor.display_name)
            })
            .map_or_else(|| "neutral".to_owned(), |entry| entry.role.key().to_owned())
    };

    RoleplayActorView {
        actor_key: actor.actor_key.clone(),
        display_name: actor.display_name.clone(),
        is_party_hero: actor.is_party_hero,
        location_id: location_id.to_owned(),
        role,
        dominant_emotion: actor.dominant_emotion.clone(),
        speaking: actor.speaking,
        speech_beat: actor.speech_beat,
        from_minute: None,
        until_minute: None,
        next_location_id: None,
        ready_emotions,
        has_talking_frames,
        fallback_picture: filter_transparent_sprite(media_dir, actor.fallback_picture.clone()),
        layer: if actor.layer.eq_ignore_ascii_case("background") && !actor.is_party_hero {
            "background".to_owned()
        } else {
            "foreground".to_owned()
        },
        damage_state: if actor.damage_state.trim().is_empty() {
            "none".to_owned()
        } else {
            actor.damage_state.clone()
        },
        pose_map,
    }
}

fn build_host_snapshot(
    app: &Arc<AppState>,
    spine: &StorySpineState,
    location_id: &str,
    pov_id: &str,
    actors: &[StagedActorInput],
) -> RoleplayHostSnapshot {
    let clock = &spine.world_clock;
    let timestamp = clock.timestamp();
    let total_minutes = u64::from(clock.day.saturating_sub(1))
        .saturating_mul(1_440)
        .saturating_add(u64::from(clock.hour % 24) * 60)
        .saturating_add(u64::from(clock.minute % 60));
    let clock_view = RoleplayClockView {
        day: clock.day.max(1),
        hour: clock.hour % 24,
        minute: clock.minute % 60,
        total_minutes,
        period: clock.period.key().to_owned(),
    };

    let locations: Vec<RoleplayLocationView> = spine
        .location_plans
        .iter()
        .map(|plan| {
            let first_pov = plan
                .povs
                .first()
                .map_or_else(|| pov_id.to_owned(), |pov| pov.pov_id.clone());
            RoleplayLocationView {
                location_id: plan.location_id.clone(),
                name: plan.name.clone(),
                pov_id: first_pov,
                lighting_mode: plan.lighting_mode.key().to_owned(),
                style_anchor: plan.style_anchor.clone(),
                adjacent_locations: plan.adjacent_locations.clone(),
                povs: plan.povs.iter().map(|pov| pov.pov_id.clone()).collect(),
            }
        })
        .collect();

    let current_location = locations
        .iter()
        .find(|loc| loc.location_id.eq_ignore_ascii_case(location_id))
        .cloned()
        .map_or_else(
            || RoleplayLocationView {
                location_id: location_id.to_owned(),
                name: location_id.to_owned(),
                pov_id: pov_id.to_owned(),
                lighting_mode: LocationLightingMode::OutdoorWindowed.key().to_owned(),
                style_anchor: String::new(),
                adjacent_locations: Vec::new(),
                povs: vec![pov_id.to_owned()],
            },
            |mut loc| {
                loc.location_id = location_id.to_owned();
                loc.pov_id = pov_id.to_owned();
                loc
            },
        );

    let media_dir = media_directory(app.playground().files());
    let mut party = Vec::new();
    let mut npcs = Vec::new();
    for actor in actors {
        let view = build_actor_view(app.players_dir(), &media_dir, actor, location_id, spine);
        if actor.is_party_hero {
            party.push(view);
        } else {
            npcs.push(view);
        }
    }

    let registry = app.narrative().prewarm_scheduler(app).registry_snapshot();
    let mut cached_povs_set = BTreeSet::new();
    for plan in &spine.location_plans {
        let bands = lookahead_lighting_bands(plan.lighting_mode, timestamp);
        for pov in &plan.povs {
            for band in &bands {
                let key = PrewarmPlateKey::with_band(&plan.location_id, &pov.pov_id, band);
                if registry.contains(&key) {
                    cached_povs_set.insert(format!("{}:{}:{band}", plan.location_id, pov.pov_id));
                }
            }
        }
    }
    let current_mode = spine
        .location_plan(location_id)
        .map_or(LocationLightingMode::OutdoorWindowed, |p| p.lighting_mode);
    let current_band = lighting_band_for_location(current_mode, timestamp);
    if registry.contains(&PrewarmPlateKey::with_band(
        location_id,
        pov_id,
        current_band,
    )) {
        cached_povs_set.insert(format!("{location_id}:{pov_id}:{current_band}"));
    }

    RoleplayHostSnapshot {
        clock: clock_view,
        current_location,
        locations,
        party,
        npcs,
        cached_povs: cached_povs_set.into_iter().collect(),
        configured_strategy: Some(
            super::scene_plate::scene_visual_strategy_from_env()
                .key()
                .to_owned(),
        ),
        turns_in_room: spine.pacing.turns_in_current_place,
        obstacle_checks: spine.pacing.checks_on_current_obstacle,
        obstacle_turns: spine.pacing.turns_on_current_obstacle,
        turns_since_world_move: 0,
        turns_since_emotion_shift: 0,
    }
}

#[must_use]
const fn emotional_tone_to_expression_key(tone: EmotionalTone) -> &'static str {
    match tone {
        EmotionalTone::Calm => "trust",
        EmotionalTone::Warm => "affection",
        EmotionalTone::Amused => "amusement",
        EmotionalTone::Hopeful => "joy",
        EmotionalTone::Guarded | EmotionalTone::Anxious | EmotionalTone::Frightened => "fear",
        EmotionalTone::Weary | EmotionalTone::Grieving | EmotionalTone::Remorseful => "sadness",
        EmotionalTone::Bitter | EmotionalTone::Angry | EmotionalTone::Furious => "irritation",
        EmotionalTone::Awestruck => "surprise",
        EmotionalTone::Conflicted => "embarrassment",
        EmotionalTone::Defiant => "pride",
    }
}

#[must_use]
pub(crate) fn npc_actor_key(npc_name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in npc_name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "npc-unknown".to_owned()
    } else {
        format!("npc-{slug}")
    }
}

/// Resolves and projects the live Storybook Stage (seated party heroes + present `scene_npcs`)
/// onto `app`'s live [`Canvas`] and triggers bounded 1-hop POV pre-warming when
/// `StorySpineState::location_plans` is populated.
///
/// Only active when [`super::scene_plate::scene_visual_strategy_from_env`] selects
/// [`super::scene_plate::SceneVisualStrategy::Composition`]. Under `FullScreenReference`, returns
/// immediately so B-tier full-screen scene plate behavior stays completely unchanged.
pub(super) async fn sync_live_storybook_stage(
    app: &Arc<AppState>,
    location_id: &str,
    fallback_pov_id: &str,
    scene_npcs: &[super::turn_loop::SceneNpc],
    speaking_npc_name: Option<&str>,
    speech_beat: usize,
) {
    if !super::scene_plate::scene_visual_strategy_from_env().is_composition() {
        return;
    }

    struct SeatedHeroInfo {
        seat: u64,
        hero_id: u64,
        hero_name: String,
        player_name: String,
        scale_pct: u16,
    }

    let seated_heroes: Vec<SeatedHeroInfo> = {
        match app.seats().open().await {
            Ok(mut open) => {
                let books = open.books();
                let mut seated = books.records().to_vec();
                seated.sort_by_key(|record| record.seat);
                let mut rows = Vec::new();
                for record in seated {
                    let Some(hero_id) = record.hero else {
                        continue;
                    };
                    let Some(hero) = books.hero(hero_id) else {
                        continue;
                    };
                    let height_inches = hero
                        .look
                        .as_ref()
                        .and_then(|look| look.values.get("height"))
                        .and_then(|value| match value {
                            ControlValue::Number(inches) => Some(*inches),
                            ControlValue::Choice(text) => text.trim().parse::<u32>().ok(),
                        });
                    let scale_pct = compute_character_scale_pct(&hero.species, height_inches);
                    rows.push(SeatedHeroInfo {
                        seat: record.seat,
                        hero_id,
                        hero_name: hero.name.clone(),
                        player_name: record.name.clone(),
                        scale_pct,
                    });
                }
                rows
            }
            Err(_) => Vec::new(),
        }
    };

    let media_dir = media_directory(app.playground().files());
    let _atlas = app.narrative().atlas_snapshot();

    let (hero_states, npc_emotions): (Vec<(&'static str, bool)>, Vec<&'static str>) =
        app.narrative().with_v2_ref(app, |v2| {
            let graph = v2.memory.graph();
            let heroes = seated_heroes
                .iter()
                .map(|info| {
                    let seat_entity_id = format!("hero:seat_{}", info.seat);
                    let card = graph.entity(&seat_entity_id).or_else(|| {
                        graph
                            .resolve_entity_id(&info.hero_name)
                            .and_then(|id| graph.entity(id))
                    });
                    let emotion = card.map_or("trust", |entry| {
                        emotional_tone_to_expression_key(entry.emotional_state.primary_emotion)
                    });
                    let actor_key = hero_actor_key(info.hero_id);
                    let disguised = is_actor_disguised(&actor_key)
                        || card
                            .and_then(|entry| entry.visual_condition.as_deref())
                            .is_some_and(visual_condition_indicates_disguise);
                    (emotion, disguised)
                })
                .collect();
            let npcs = scene_npcs
                .iter()
                .map(|npc| {
                    let card = graph
                        .resolve_entity_id(&npc.name)
                        .and_then(|id| graph.entity(id));
                    card.map_or("trust", |entry| {
                        emotional_tone_to_expression_key(entry.emotional_state.primary_emotion)
                    })
                })
                .collect();
            (heroes, npcs)
        });

    let lua_runtime = app.narrative().lua_runtime();
    let show_nameplates = show_stage_nameplates_enabled(lua_runtime.as_ref());
    let mut actors = Vec::with_capacity(seated_heroes.len().saturating_add(scene_npcs.len()));
    let mut disguised_actors = BTreeSet::new();

    for (info, (emotion, disguised)) in seated_heroes.into_iter().zip(hero_states) {
        // Never stage opaque studio-backdrop `ready-*.png` / `portrait-*.png` rectangles as
        // full-body cutouts; only chroma-keyed transparent sprites from `ExpressionManifest`
        // render on the TV stage (otherwise the clean silhouette card renders while expressions
        // finish generating).
        let fallback_picture = None;
        let display_name = if info.hero_name.trim().is_empty() {
            format!("Hero {}", info.hero_id)
        } else {
            info.hero_name
        };
        let player_trim = info.player_name.trim();
        let player_label = if !show_nameplates {
            None
        } else if !player_trim.is_empty()
            && !player_trim.eq_ignore_ascii_case(display_name.trim())
        {
            Some(format!("{display_name} ({player_trim})"))
        } else {
            Some(display_name.clone())
        };
        let actor_key = hero_actor_key(info.hero_id);
        if disguised {
            disguised_actors.insert(actor_key.to_ascii_lowercase());
        }
        actors.push(StagedActorInput {
            actor_key,
            display_name,
            dominant_emotion: emotion.to_owned(),
            speaking: false,
            speech_beat,
            fallback_picture,
            is_party_hero: true,
            layer: "foreground".to_owned(),
            damage_state: "none".to_owned(),
            scale_pct: info.scale_pct,
            player_label,
        });
    }

    let mut seen_npc_keys = BTreeSet::new();
    for (npc, emotion) in scene_npcs.iter().zip(npc_emotions) {
        if npc.name.trim().is_empty() {
            continue;
        }
        let actor_key = npc_actor_key(&npc.name);
        if !seen_npc_keys.insert(actor_key.clone()) {
            continue;
        }
        let speaking = speaking_npc_name
            .is_some_and(|speaker| speaker.trim().eq_ignore_ascii_case(npc.name.trim()));
        // Never stage opaque rectangular `npc-portrait-session-*` headshots as full-body cutouts;
        // only transparent green-screen full-body sprites from `ExpressionManifest` render as
        // figures (otherwise the clean silhouette card renders while `npc_conjure` builds).
        let fallback_picture = None;
        actors.push(StagedActorInput {
            actor_key,
            display_name: npc.name.clone(),
            dominant_emotion: emotion.to_owned(),
            speaking,
            speech_beat,
            fallback_picture,
            is_party_hero: false,
            layer: if speaking {
                "foreground".to_owned()
            } else {
                npc.stage_layer.as_str().to_owned()
            },
            damage_state: npc.damage_state.as_str().to_owned(),
            scale_pct: 100,
            player_label: None,
        });
    }

    let spine = app.narrative().spine_snapshot();
    let pov_id = spine
        .location_plan(location_id)
        .and_then(|plan| plan.povs.first())
        .map_or(fallback_pov_id, |pov| pov.pov_id.as_str());

    let snapshot = build_host_snapshot(app, &spine, location_id, pov_id, &actors);
    let active_speaker = actors
        .iter()
        .find(|actor| actor.speaking)
        .map(|actor| actor.actor_key.clone());
    let event_kind = if spine.pacing.turns_in_current_place == 0 && speaking_npc_name.is_none() {
        "scene_open"
    } else {
        "turn"
    };
    let event = RoleplayEvent {
        kind: event_kind.to_owned(),
        turn_index: u64::from(spine.pacing.turns_in_current_place),
        location_id: location_id.to_owned(),
        pov_id: pov_id.to_owned(),
        room_changed: spine.pacing.turns_in_current_place == 0,
        pov_changed: false,
        lighting_changed: false,
        room_dirty: false,
        turn_render_requested: false,
        requested_time_advance_min: 0,
        active_speaker,
        payload: serde_json::json!({
            "actor_count": actors.len(),
            "speaking_npc": speaking_npc_name,
            "speech_beat": speech_beat,
        }),
    };

    let dispatched_stage = lua_runtime
        .dispatch_event(Some(app.as_ref()), &event, snapshot)
        .filter(|dispatch| {
            dispatch.commands.iter().any(|cmd| {
                matches!(
                    cmd,
                    RoleplayCommand::StageFigure { .. }
                        | RoleplayCommand::ClearStaleFigures { .. }
                )
            })
        });

    // Sync active scene lighting band into TV CSS custom properties (`--stage-light-filter`,
    // `--stage-light-tint`, `--df-figure-filter`) so cutout figures adopt the scene's lighting
    // mood instead of reading like studio-lit stickers.
    let lighting_mode = spine
        .location_plan(location_id)
        .map_or(LocationLightingMode::OutdoorWindowed, |p| p.lighting_mode);
    let raw_band = lighting_band_for_location(lighting_mode, spine.world_clock.timestamp());
    let effective_band = if raw_band == "day" && (7..10).contains(&(spine.world_clock.hour % 24)) {
        "morning"
    } else {
        raw_band
    };
    let (stage_light_filter, stage_light_tint) = match effective_band {
        "dawn" => (
            "saturate(0.86) contrast(0.93) brightness(0.92) sepia(0.12) drop-shadow(-0.4cqw 0.2cqw 0.85cqw rgba(16, 12, 24, 0.50))",
            "rgba(248, 174, 126, 0.10)",
        ),
        "morning" => (
            "saturate(0.88) contrast(0.93) brightness(0.95) sepia(0.08) drop-shadow(-0.35cqw 0.2cqw 0.8cqw rgba(12, 10, 18, 0.46))",
            "rgba(252, 228, 186, 0.06)",
        ),
        "dusk" => (
            "saturate(0.90) contrast(0.95) brightness(0.86) sepia(0.18) drop-shadow(-0.5cqw 0.25cqw 0.95cqw rgba(18, 8, 12, 0.58))",
            "rgba(228, 118, 68, 0.14)",
        ),
        "night" => (
            "saturate(0.74) contrast(0.96) brightness(0.75) hue-rotate(-10deg) drop-shadow(-0.4cqw 0.25cqw 1.0cqw rgba(2, 5, 14, 0.74))",
            "rgba(22, 40, 86, 0.22)",
        ),
        "indoor_fixed" => (
            "saturate(0.88) contrast(0.94) brightness(0.90) sepia(0.12) drop-shadow(-0.35cqw 0.2cqw 0.85cqw rgba(12, 8, 6, 0.58))",
            "rgba(216, 148, 72, 0.11)",
        ),
        _ => (
            "saturate(0.84) contrast(0.92) brightness(0.94) sepia(0.06) drop-shadow(-0.4cqw 0.2cqw 0.8cqw rgba(4, 8, 16, 0.45))",
            "rgba(216, 228, 244, 0.04)",
        ),
    };
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::SetCssVar {
        name: "--stage-light-filter".to_owned(),
        value: stage_light_filter.to_owned(),
    });
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::SetCssVar {
        name: "--stage-light-tint".to_owned(),
        value: stage_light_tint.to_owned(),
    });
    let _ = lua_runtime.apply_ui_crud(UiCrudRequest::SetCssVar {
        name: "--df-figure-filter".to_owned(),
        value: "var(--stage-light-filter)".to_owned(),
    });

    if let Some(dispatch) = dispatched_stage {
        execute_roleplay_commands_with_actors(
            app,
            location_id,
            pov_id,
            &dispatch.commands,
            &actors,
            &disguised_actors,
        )
        .await;
    } else {
        let world_minute = u64::from(spine.world_clock.day.saturating_sub(1))
            .saturating_mul(1_440)
            .saturating_add(u64::from(spine.world_clock.hour % 24) * 60)
            .saturating_add(u64::from(spine.world_clock.minute % 60));
        let hook_input = DirectorHookInput {
            location_id: location_id.to_owned(),
            pov_id: pov_id.to_owned(),
            turn_index: 0,
            world_minute,
            payload: serde_json::json!({
                "actor_count": actors.len(),
                "speaking_npc": speaking_npc_name,
                "speech_beat": speech_beat,
            }),
        };
        let hook_output = lua_runtime.run_director_hook(
            Some(app.as_ref()),
            DirectorHookKind::PostTurn,
            &hook_input,
        );
        let effective_pov = hook_output
            .as_ref()
            .and_then(|output| output.pov_override.as_deref())
            .map(str::trim)
            .filter(|pov| !pov.is_empty())
            .unwrap_or(pov_id);

        let mut plan = resolve_storybook_stage_with_lua(
            app.players_dir(),
            location_id,
            effective_pov,
            &actors,
            lua_runtime.as_ref(),
            Some(app.as_ref()),
        );
        for fig in &mut plan.figures {
            if disguised_actors.contains(&fig.actor_key.trim().to_ascii_lowercase()) {
                fig.disguised = true;
            }
        }
        sync_storybook_stage_to_canvas(app, &plan).await;
    }

    // Kick off background expression generation for any seated hero or staged NPC that does not
    // yet have a ready transparent cutout manifest (strictly during active roleplay).
    if app.narrative().world_clock_phase().is_running()
        && let Some(look) = app.look()
    {
        let expressions = look.expressions_pipeline();
        if expressions.is_enabled() {
            for actor in &actors {
                let has_ready = load_expression_manifest(app.players_dir(), &actor.actor_key)
                    .is_some_and(|m| {
                        m.sets.values().any(|s| {
                            s.status == ExpressionSetStatus::Ready
                                && s.frames.iter().any(|frame| {
                                    filter_transparent_sprite(&media_dir, Some(frame.clone()))
                                        .is_some()
                                })
                        })
                    });
                if has_ready {
                    continue;
                }
                if actor.is_party_hero {
                    if let Some(hero_id) = actor
                        .actor_key
                        .strip_prefix("hero-")
                        .and_then(|raw| raw.parse::<u64>().ok())
                    {
                        let _ = expressions.trigger_for_hero(app, hero_id).await;
                    }
                    continue;
                }
                let visual_brief = spine
                    .cast_schedule
                    .iter()
                    .find(|e| {
                        e.actor_id.eq_ignore_ascii_case(&actor.actor_key)
                            || e.display_name.eq_ignore_ascii_case(&actor.display_name)
                    })
                    .map(|e| e.visual_brief.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        scene_npcs
                            .iter()
                            .find(|n| n.name.eq_ignore_ascii_case(&actor.display_name))
                            .map(|n| n.look.clone())
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| actor.display_name.clone());
                let _ = expressions
                    .trigger_for_npc_in_scene(
                        app,
                        actor.actor_key.clone(),
                        actor.display_name.clone(),
                        visual_brief,
                        actor.dominant_emotion.clone(),
                    )
                    .await;
            }
        }
    }

    if !spine.location_plans.is_empty() {
        let scheduler = app.narrative().prewarm_scheduler(app);
        scheduler.schedule_for_location(app, &spine, location_id, spine.world_clock.timestamp());
    }
}

#[cfg(test)]
mod stage_visual_tests {
    use super::{
        LISTENER_STAGE_Y, SPEAKER_STAGE_Y, StagedActorInput, compute_character_scale_pct,
        has_transparent_corners, is_actor_disguised, resolve_storybook_stage, set_actor_disguised,
        visual_condition_indicates_disguise,
    };

    fn write_test_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
        let file = std::fs::File::create(path).expect("create test PNG");
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("write PNG header");
        writer.write_image_data(rgba).expect("write PNG data");
    }

    #[test]
    fn has_transparent_corners_rejects_opaque_backdrop_and_accepts_cutout() {
        let temp = tempfile::TempDir::new().expect("tempdir");
        let opaque_path = temp.path().join("opaque.png");
        let cutout_path = temp.path().join("cutout.png");

        // Solid opaque 8x8 RGBA studio backdrop -> must be rejected.
        let opaque_rgba = vec![200u8, 180, 160, 255].repeat(8 * 8);
        write_test_png(&opaque_path, 8, 8, &opaque_rgba);
        assert!(!has_transparent_corners(&opaque_path));

        // Transparent corners with centered opaque body -> must be accepted.
        let mut cutout_rgba = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                let idx = (y * 8 + x) * 4;
                cutout_rgba[idx..idx + 4].copy_from_slice(&[140, 110, 90, 255]);
            }
        }
        write_test_png(&cutout_path, 8, 8, &cutout_rgba);
        assert!(has_transparent_corners(&cutout_path));
    }

    #[test]
    fn compute_character_scale_pct_scales_gnome_human_and_goliath() {
        // 3'5" (41 in) Gnome -> 62..=70%
        let gnome = compute_character_scale_pct("Gnome", Some(41));
        assert!((62..=70).contains(&gnome), "expected 62..=70, got {gnome}");

        // 6'0" (72 in) Human -> 100%
        assert_eq!(compute_character_scale_pct("Human", Some(72)), 100);

        // 7'0" (84 in) Goliath -> 105..=112%
        let goliath = compute_character_scale_pct("Goliath", Some(84));
        assert!(
            (105..=112).contains(&goliath),
            "expected 105..=112, got {goliath}"
        );

        // Species fallback when height is omitted
        assert_eq!(compute_character_scale_pct("Gnome", None), 64);
        assert_eq!(compute_character_scale_pct("Goliath", None), 108);
        assert_eq!(compute_character_scale_pct("Human", None), 100);
    }

    #[test]
    fn crowd_stage_staggers_depth_layers_and_separates_active_speaker() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let make_actor = |key: &str, name: &str, is_hero: bool, speaking: bool, layer: &str| {
            StagedActorInput {
                actor_key: key.to_owned(),
                display_name: name.to_owned(),
                dominant_emotion: "trust".to_owned(),
                speaking,
                speech_beat: 0,
                fallback_picture: None,
                is_party_hero: is_hero,
                layer: layer.to_owned(),
                damage_state: "none".to_owned(),
                scale_pct: 100,
                player_label: None,
            }
        };
        let actors = vec![
            make_actor("hero-1", "Kael", true, false, "foreground"),
            make_actor("hero-2", "Lyra", true, false, "foreground"),
            make_actor("npc-1", "Maren", false, false, "foreground"),
            make_actor("npc-2", "Tobin", false, false, "foreground"),
            make_actor("npc-3", "Elsie", false, true, "background"),
            make_actor("npc-4", "Bram", false, false, "foreground"),
            make_actor("npc-5", "Sera", false, false, "foreground"),
            make_actor("npc-6", "Oren", false, false, "foreground"),
        ];

        let plan = resolve_storybook_stage(dir.path(), "market_arch", "establishing", &actors);
        assert_eq!(plan.figures.len(), 8);

        let speaker = plan
            .figures
            .iter()
            .find(|fig| fig.actor_key == "npc-3")
            .expect("speaking NPC present");
        assert_eq!(speaker.layer, "foreground");
        assert!(speaker.speaking);

        let fg_others: Vec<_> = plan
            .figures
            .iter()
            .filter(|fig| fig.actor_key != "npc-3" && fig.layer == "foreground")
            .collect();
        let bg_npcs: Vec<_> = plan
            .figures
            .iter()
            .filter(|fig| fig.layer == "background")
            .collect();
        assert!(!bg_npcs.is_empty(), "excess crowd NPCs must stagger into background");

        // Speaker must have higher z-index and clear horizontal separation from all other
        // foreground figures.
        for other in &fg_others {
            assert!(speaker.z_index > other.z_index);
            assert!(
                (speaker.x_percent - other.x_percent).abs() >= 14.0,
                "speaker at {} too close to {} at {}",
                speaker.x_percent,
                other.actor_key,
                other.x_percent
            );
        }

        // Background crowd spreads across center-to-right stage width instead of crowding one edge.
        let min_bg_x = bg_npcs
            .iter()
            .map(|fig| fig.x_percent)
            .fold(f32::INFINITY, f32::min);
        let max_bg_x = bg_npcs
            .iter()
            .map(|fig| fig.x_percent)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_bg_x - min_bg_x >= 30.0,
            "expected wide background crowd spread, got {min_bg_x}..={max_bg_x}"
        );
    }

    #[test]
    fn disguise_registry_and_visual_condition_flag_staged_hero() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        assert!(visual_condition_indicates_disguise(
            "Disguise Self: disguised as a dockworker"
        ));
        assert!(visual_condition_indicates_disguise("arcane illusion glamour"));
        assert!(!visual_condition_indicates_disguise("mud-splattered cloak"));

        let key = "hero-disguise-test-99";
        set_actor_disguised(key, true);
        assert!(is_actor_disguised(key));

        let actors = vec![StagedActorInput {
            actor_key: key.to_owned(),
            display_name: "Vex".to_owned(),
            dominant_emotion: "trust".to_owned(),
            speaking: false,
            speech_beat: 0,
            fallback_picture: None,
            is_party_hero: true,
            layer: "foreground".to_owned(),
            damage_state: "none".to_owned(),
            scale_pct: 100,
            player_label: Some("Vex".to_owned()),
        }];
        let plan = resolve_storybook_stage(dir.path(), "harbor", "establishing", &actors);
        assert_eq!(plan.figures.len(), 1);
        assert!(plan.figures[0].disguised);
        assert_eq!(
            plan.figures[0].fields_map().get("disguised"),
            Some(&serde_json::Value::Bool(true))
        );
        assert!(LISTENER_STAGE_Y <= 80.0 && SPEAKER_STAGE_Y <= 80.0);

        set_actor_disguised(key, false);
        assert!(!is_actor_disguised(key));
    }

    #[test]
    fn parse_show_stage_nameplates_lua_defaults_off_and_honors_live_toggle() {
        assert!(!super::parse_show_stage_nameplates_lua(""));
        assert!(!super::parse_show_stage_nameplates_lua(
            "M.show_stage_nameplates = false\n"
        ));
        assert!(!super::parse_show_stage_nameplates_lua(
            "-- M.show_stage_nameplates = true\nM.show_stage_nameplates = false\n"
        ));
        assert!(super::parse_show_stage_nameplates_lua(
            "M.show_stage_nameplates = true\n"
        ));
    }
}
