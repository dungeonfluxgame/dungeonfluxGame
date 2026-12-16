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
use std::path::Path;
use std::sync::Arc;

use df_knowledge::memory::EmotionalTone;
use df_roleplay_script::{
    DirectorHookInput, DirectorHookKind, RoleplayActorView, RoleplayClockView, RoleplayCommand,
    RoleplayEvent, RoleplayHostSnapshot, RoleplayLocationView, StageActorInput, StageComposeInput,
    StageFigureOutput,
};
use df_table::canvas::CanvasEffect;
use df_table::element::{
    CANVAS_HEIGHT_UNITS, CANVAS_WIDTH_UNITS, ElementId, FieldName, FieldValue, KindName, Position,
};
use df_table::field_type::FieldType;
use df_table::kind::{FieldDefinition, KindDefinition, KindRegistry};
use serde_json::Value;

use super::lua_runtime::RoleplayLuaRuntime;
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

/// Grounded vertical baselines (`y_percent`) for listeners and active speakers.
pub(crate) const LISTENER_STAGE_Y: f32 = 82.0;
pub(crate) const SPEAKER_STAGE_Y: f32 = 84.0;

/// Subtle scale emphasis separating the active TTS speaker from listening figures.
pub(crate) const SPEAKER_STAGE_SCALE: f32 = 1.06;
pub(crate) const LISTENER_STAGE_SCALE: f32 = 0.96;

/// Base z-index bands guaranteeing active speakers always render in front of listeners.
pub(crate) const LISTENER_BASE_Z_INDEX: u16 = 10;
pub(crate) const SPEAKER_BASE_Z_INDEX: u16 = 50;
const MAX_Z_INDEX_OFFSET: u16 = 30;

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
    pub(crate) z_index: u16,
}

impl StagedFigurePlacement {
    /// Emits the presentational `fields` map (`"mood"`, `"speaking"`, `"facing"`) consumed by
    /// `df-playground/src/figure.rs` (`figure_mood`, `figure_speaking`, `figure_facing_flipped`).
    #[must_use]
    pub(crate) fn fields_map(&self) -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("facing".to_owned(), Value::String(self.facing.to_owned()));
        fields.insert("mood".to_owned(), Value::String(self.mood.clone()));
        fields.insert("speaking".to_owned(), Value::Bool(self.speaking));
        fields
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

    let mut hero_slot = 0_usize;
    let mut npc_slot = 0_usize;
    let mut figures = Vec::with_capacity(actors.len());

    for (order_idx, actor) in actors.iter().enumerate() {
        let manifest = load_expression_manifest(players_dir, &actor.actor_key);
        let picture = resolve_actor_pose_from_manifest(manifest.as_ref(), actor);

        let (side, x_percent) = if single_actor {
            (StageSide::Center, SINGLE_ACTOR_CENTER_X)
        } else if actor.is_party_hero {
            let x = distribute_slot(hero_slot, hero_count, HERO_STAGE_MIN_X, HERO_STAGE_MAX_X);
            hero_slot = hero_slot.saturating_add(1);
            (StageSide::Left, x)
        } else {
            let x = distribute_slot(npc_slot, npc_count, NPC_STAGE_MIN_X, NPC_STAGE_MAX_X);
            npc_slot = npc_slot.saturating_add(1);
            (StageSide::Right, x)
        };

        let (y_percent, scale, base_z) = if actor.speaking {
            (SPEAKER_STAGE_Y, SPEAKER_STAGE_SCALE, SPEAKER_BASE_Z_INDEX)
        } else {
            (
                LISTENER_STAGE_Y,
                LISTENER_STAGE_SCALE,
                LISTENER_BASE_Z_INDEX,
            )
        };
        let z_offset = u16::try_from(order_idx)
            .unwrap_or(MAX_Z_INDEX_OFFSET)
            .min(MAX_Z_INDEX_OFFSET);
        let z_index = base_z.saturating_add(z_offset);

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
            z_index,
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
    let scale = if figure.scale.is_finite() && figure.scale > 0.0 {
        figure.scale
    } else if figure.speaking {
        SPEAKER_STAGE_SCALE
    } else {
        LISTENER_STAGE_SCALE
    };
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
        z_index: figure.z_index,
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
        });
        manifests.insert(actor.actor_key.as_str(), manifest);
        fallbacks.insert(actor.actor_key.as_str(), actor.fallback_picture.as_deref());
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
            map_lua_figure_to_placement(figure, manifest, fallback)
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

fn build_figure_fields(
    kind: &KindDefinition,
    placement: &StagedFigurePlacement,
) -> BTreeMap<FieldName, FieldValue> {
    let mut fields = BTreeMap::new();

    if let Some(label_name) = kind
        .label_field
        .clone()
        .or_else(|| FieldName::new("name").ok())
        && let Some(label_def) = kind.field(&label_name)
    {
        let label_text = if placement.display_name.trim().is_empty() {
            placement.actor_key.as_str()
        } else {
            placement.display_name.as_str()
        };
        if let Some(value) = field_value_for_text(label_def, label_text) {
            fields.insert(label_name, value);
        }
    }

    if let Some(picture) = placement.picture.as_deref()
        && let Ok(portrait_name) = FieldName::new("portrait")
        && let Some(portrait_def) = kind.field(&portrait_name)
        && let Some(value) = field_value_for_text(portrait_def, picture)
    {
        fields.insert(portrait_name, value);
    }

    if !placement.mood.is_empty()
        && let Ok(mood_name) = FieldName::new("mood")
        && let Some(mood_def) = kind.field(&mood_name)
        && let Some(value) = field_value_for_text(mood_def, &placement.mood)
    {
        fields.insert(mood_name, value);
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

    fields
}

/// Projects `plan.figures` onto `app`'s live [`Canvas`] using the registered portrait/figure kind,
/// updating positions and presentational fields (`portrait`, `mood`, `speaking`, `facing`) and
/// despawning stale `sb_*` storybook figures that are no longer in `plan.figures`.
///
/// Degrades cleanly as a no-op (without panicking) if `app`'s canvas has no portrait figure kind
/// registered.
pub(crate) async fn sync_storybook_stage_to_canvas(app: &Arc<AppState>, plan: &StorybookStagePlan) {
    let changed = {
        let mut canvas = app.canvas();
        let Some(kind_def) = select_figure_kind(canvas.registry()) else {
            return;
        };

        let mut desired_ids = BTreeSet::new();
        let mut any_changed = false;

        for placement in &plan.figures {
            let Some(element_id) = storybook_element_id(&placement.actor_key) else {
                continue;
            };
            if !desired_ids.insert(element_id.clone()) {
                continue;
            }
            let position =
                stage_percent_to_canvas_position(placement.x_percent, placement.y_percent);
            let fields = build_figure_fields(&kind_def, placement);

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
        for stale_id in stale_ids {
            if canvas
                .apply(CanvasEffect::Despawn { id: stale_id }, app.sink())
                .is_ok()
            {
                any_changed = true;
            }
        }

        any_changed
    };

    if changed {
        app.announce_change();
    }

    app.record_line(format!(
        "NARRATIVE storybook_stage_synced location={} pov={} figures={}",
        plan.location_id,
        plan.pov_id,
        plan.figures.len(),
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
    let mut figures = Vec::new();
    let mut effective_location = location_id.to_owned();
    let mut effective_pov = pov_id.to_owned();
    let mut clear_stale_empty = false;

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
            } => {
                let normalized_picture = picture
                    .as_deref()
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                    .map(ToOwned::to_owned);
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
                let clamped_scale = if scale.is_finite() && *scale > 0.0 {
                    *scale
                } else if *speaking {
                    SPEAKER_STAGE_SCALE
                } else {
                    LISTENER_STAGE_SCALE
                };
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
                    z_index: *z_index,
                });
            }
            RoleplayCommand::ClearStaleFigures { keep_actor_keys } => {
                if keep_actor_keys.is_empty() {
                    clear_stale_empty = true;
                }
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

    if !figures.is_empty() || clear_stale_empty {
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
            if key == EXPRESSION_TALKING_KEY {
                has_talking_frames = true;
            } else {
                ready_emotions.push(key.clone());
            }
            pose_map.insert(key, set.frames);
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
        fallback_picture: actor.fallback_picture.clone(),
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

    let mut party = Vec::new();
    let mut npcs = Vec::new();
    for actor in actors {
        let view = build_actor_view(app.players_dir(), actor, location_id, spine);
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
fn npc_actor_key(npc_name: &str) -> String {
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

    let seated_heroes: Vec<(u64, u64, String, Option<String>, Option<String>)> = {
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
                    rows.push((
                        record.seat,
                        hero_id,
                        hero.name.clone(),
                        hero.portrait.clone(),
                        hero.pack.portrait.picture().map(str::to_owned),
                    ));
                }
                rows
            }
            Err(_) => Vec::new(),
        }
    };

    let media_dir = media_directory(app.playground().files());
    let atlas = app.narrative().atlas_snapshot();

    let (hero_emotions, npc_emotions): (Vec<&'static str>, Vec<&'static str>) =
        app.narrative().with_v2_ref(app, |v2| {
            let graph = v2.memory.graph();
            let heroes = seated_heroes
                .iter()
                .map(|(seat, _, name, _, _)| {
                    let seat_entity_id = format!("hero:seat_{seat}");
                    let card = graph.entity(&seat_entity_id).or_else(|| {
                        graph
                            .resolve_entity_id(name)
                            .and_then(|id| graph.entity(id))
                    });
                    card.map_or("trust", |entry| {
                        emotional_tone_to_expression_key(entry.emotional_state.primary_emotion)
                    })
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

    let mut actors = Vec::with_capacity(seated_heroes.len().saturating_add(scene_npcs.len()));

    for ((_, hero_id, name, hero_portrait, pack_portrait), emotion) in
        seated_heroes.into_iter().zip(hero_emotions)
    {
        let ready_file = format!("ready-{hero_id}.png");
        let portrait_file = format!("portrait-{hero_id}.png");
        let fallback_picture = if media_dir.join(&ready_file).is_file() {
            Some(ready_file)
        } else if media_dir.join(&portrait_file).is_file() {
            Some(portrait_file)
        } else {
            hero_portrait.or(pack_portrait)
        };
        let display_name = if name.trim().is_empty() {
            format!("Hero {hero_id}")
        } else {
            name
        };
        actors.push(StagedActorInput {
            actor_key: hero_actor_key(hero_id),
            display_name,
            dominant_emotion: emotion.to_owned(),
            speaking: false,
            speech_beat,
            fallback_picture,
            is_party_hero: true,
        });
    }

    for (npc, emotion) in scene_npcs.iter().zip(npc_emotions) {
        let speaking = speaking_npc_name
            .is_some_and(|speaker| speaker.trim().eq_ignore_ascii_case(npc.name.trim()));
        let fallback_picture = atlas
            .as_ref()
            .and_then(|atlas_ref| atlas_ref.npc_portrait(&npc.name))
            .map(str::to_owned);
        actors.push(StagedActorInput {
            actor_key: npc_actor_key(&npc.name),
            display_name: npc.name.clone(),
            dominant_emotion: emotion.to_owned(),
            speaking,
            speech_beat,
            fallback_picture,
            is_party_hero: false,
        });
    }

    let spine = app.narrative().spine_snapshot();
    let pov_id = spine
        .location_plan(location_id)
        .and_then(|plan| plan.povs.first())
        .map_or(fallback_pov_id, |pov| pov.pov_id.as_str());

    let lua_runtime = app.narrative().lua_runtime();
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
            dispatch
                .commands
                .iter()
                .any(|cmd| matches!(cmd, RoleplayCommand::StageFigure { .. }))
        });

    if let Some(dispatch) = dispatched_stage {
        execute_roleplay_commands(app, location_id, pov_id, &dispatch.commands).await;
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

        let plan = resolve_storybook_stage_with_lua(
            app.players_dir(),
            location_id,
            effective_pov,
            &actors,
            lua_runtime.as_ref(),
            Some(app.as_ref()),
        );
        sync_storybook_stage_to_canvas(app, &plan).await;
    }

    if !spine.location_plans.is_empty() {
        let scheduler = app.narrative().prewarm_scheduler(app);
        scheduler.schedule_for_location(app, &spine, location_id, spine.world_clock.timestamp());
    }
}
