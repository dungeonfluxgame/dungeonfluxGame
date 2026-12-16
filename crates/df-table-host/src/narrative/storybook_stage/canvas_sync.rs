//! Canvas figure projection: maps resolved [`StorybookStagePlan`] figures onto live `sb_*`
//! [`df_table::canvas::Canvas`] elements, reconciles stale figures, and triggers TV CSS and SAM
//! silhouette layout updates.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use df_table::canvas::CanvasEffect;
use df_table::element::{ElementId, FieldName, FieldValue, KindName};
use df_table::field_type::FieldType;
use df_table::kind::{FieldDefinition, KindDefinition, KindRegistry};

use super::css_sync::{show_stage_nameplates_enabled, sync_stage_tv_styles};
use super::layout::filter_transparent_sprite;
use super::sam_mask::sync_storybook_sam_layout;
use super::types::{
    STORYBOOK_ELEMENT_PREFIX, StagedFigurePlacement, StorybookStagePlan, normalize_scale_pct,
    stage_percent_to_canvas_position, storybook_element_id,
};
use crate::media_library::media_directory;
use crate::state::AppState;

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

    sync_stage_tv_styles(
        lua_runtime.as_ref(),
        &sanitized_figures,
        &despawned_ids,
        show_nameplates,
    );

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
