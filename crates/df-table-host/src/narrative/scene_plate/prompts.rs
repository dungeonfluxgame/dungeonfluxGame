//! Scene-plate, composition-background, beat-inset, and NPC-portrait prompt construction,
//! budgeting, avoidance terms, and hot-reloaded Lua prompt policy resolution.

use std::collections::BTreeMap;

use df_imagery::cast_sheet::CAST_SHEET_AVOID_TERMS;
use df_imagery::prompt_budget::{
    PromptBudgetConfig, ScenePromptSections, compose_scene_prompt, per_character_budget_chars,
    truncate_at_word_boundary,
};

use super::cache::lighting_band_from_clock;
use super::cast::SeatedHeroVisual;
use super::policy::{CameraShot, SceneVisualStrategy};
use crate::movement::brief::BriefStyle;
use crate::narrative::story_spine::WorldClock;
use crate::narrative::turn_loop::SceneNpc;
use crate::speech::Speech;
use crate::state::AppState;
use crate::world::atlas::{MAXIMUM_ZONES_PER_ROOM, PartyStaging, RoomBlueprint, RoomState};

/// Maximum characters kept in a beat inset's caption pill on the shared TV.
const MAXIMUM_INSET_CAPTION_CHARS: usize = 96;
/// Maximum character length of one hero or NPC visual condition clause injected into scene-plate
/// prompts (`ALPHA-141`).
const MAXIMUM_VISUAL_CONDITION_CHARS: usize = 160;
/// Safe prompt length cap well below backend text limits (4,000 chars) so room blueprints,
/// seated heroes, gaze/eye-line direction, and photorealism closing rules are never clipped
/// (`ALPHA-068`, `ALPHA-122`).
pub(in crate::narrative) const MAXIMUM_SCENE_PROMPT_CHARS: usize = 3_400;
/// Gaze, eye-line, and focal-point composition directive preserved in every scene-plate prompt
/// (`ALPHA-122`).
pub(in crate::narrative) const HOUSE_EYE_LINE_DIRECTION: &str = concat!(
    "Gaze & focal point: every visible hero and NPC directs their eye-line, head turn, and ",
    "body posture naturally toward the scene's active focal person, speaking character, focal ",
    "object, or point of tension—never staring blankly off-camera or at unrelated walls or ",
    "empty corners."
);
/// Default standing/non-seated posture directive preserved in every scene-plate prompt so the
/// image generator never spontaneously seats standing heroes around an invented table
/// (`ALPHA-123`).
pub(in crate::narrative) const HOUSE_POSTURE_DIRECTION: &str = concat!(
    "Posture & staging: keep characters in the exact posture described by current action and ",
    "staging—standing on foot by default, never spontaneously seated around a table unless ",
    "explicitly stated."
);
/// Photorealistic live-action 35mm closing directive appended to every scene-plate prompt
/// (`ALPHA-068`).
const HOUSE_PHOTOREALISM_CLOSING: &str = concat!(
    "Photorealistic live-action dark-fantasy cinema film still shot on real 35mm film ",
    "cinema lens; natural film grain, realistic skin pores, real weathered leather, ",
    "worn wool, rough linen, wet timber, and damp stone, practical costume and set design, ",
    "naturalistic moody practical light. Strictly NOT a painting, illustration, concept art, ",
    "oil-paint brushstrokes, heavy ink outlines, comic, anime, cartoon, digital-painting ",
    "gloss, digital art, or 3D CGI render. Strictly PG-13 with no explicit content."
);
/// Character cap on per-turn `visual_beat` inside [`build_room_plate_prompt_with_context`] so
/// locked room blueprint details and house closing rules are never crowded out.
const MAXIMUM_VISUAL_BEAT_CHARS: usize = 320;
/// Character cap on each hero's inline visual summary inside `format_heroes_manifest` so verbose
/// Look Studio paragraphs never starve room staging, occupants, or blueprint body text (full hero
/// reference sheets `ref-*.png` are attached as image inputs; `ALPHA-123`).
pub(in crate::narrative) const MAXIMUM_HERO_INLINE_CHARS: usize = 180;
/// Empty-foreground environment framing directive enforced on every
/// [`SceneVisualStrategy::Composition`] background plate so characters are staged cleanly as
/// foreground cutouts without diffusion-baked people, giant faces, or oversized props (`V-ART02`).
pub(super) const COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION: &str = concat!(
    "Photorealistic live-action 35mm cinema empty practical film-set backdrop plate for live ",
    "staged character cutouts: shoot at true eye-level human-scale architectural perspective ",
    "(camera ~5.5 ft / 1.65 m off the ground, wide cinema establishing lens, natural film ",
    "grain, real weathered timber, damp stone, worn iron, and naturalistic moody lighting) ",
    "with clear, open, unobstructed ground, cobblestones, or floorboards across the lower-middle ",
    "foreground so full-body human-height live-action characters can stand naturally on the ",
    "floor. Strictly NO people, NO heroes, NO NPCs, NO faces, NO portraits, NO departing ",
    "figures, and NO duplicate characters anywhere in the foreground or midground (the live ",
    "cutout cast is composited on top of this empty practical set). Keep all tables, counters, ",
    "bars, signs, charter boards, parchment notices, and wax seals at realistic human-scale ",
    "distance—NEVER macro close-ups, NEVER giant countertops, NEVER giant wax seals, and NEVER ",
    "oversized foreground props dominating behind the cast."
);
/// Negative-prompt avoidance terms appended in [`SceneVisualStrategy::Composition`] mode so
/// background plates keep the foreground/midground strictly clear of people, faces, and
/// oversized macro props (`V-ART02`).
const COMPOSITION_AVOID_TERMS: &[&str] = &[
    "people",
    "person",
    "characters",
    "heroes",
    "npcs",
    "crowd",
    "pedestrians",
    "merchants",
    "bystanders",
    "foreground figures",
    "midground figures",
    "foreground silhouettes",
    "duplicate characters",
    "portraits",
    "faces",
    "giant faces",
    "hands",
    "macro close-up",
    "oversized props",
    "giant countertop",
    "giant wax seal",
];
/// Concise anti-grid guardrail folded into `house_closing` whenever a composite Cast Reference
/// Contact Sheet is attached (`ALPHA-134` Phase 3).
pub(super) const CAST_SHEET_CLOSING_GUARD: &str = concat!(
    "Render ONE single continuous live-action frame using each cast-sheet tile solely for face, ",
    "hair, build, age, and clothing—never a grid, collage, panel border, or split-screen."
);
/// Shared NPC physical-condition emphasis clause injected into turn and room scene-plate prompts.
const NPC_VISUAL_CONDITION_CLAUSE: &str = " — CURRENT PHYSICAL CONDITION visibly rendered on top \
     of their locked reference face and clothing: ";

/// Builds an opening scene-plate prompt using DungeonFlux's house photography style
/// (`BriefStyle::default()`), omitting hero proper names so no names appear on signboards.
#[cfg(test)]
pub(in crate::narrative) fn build_opening_plate_prompt(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
) -> String {
    build_opening_plate_prompt_with_clock(location, atmosphere, heroes, None)
}

/// Builds an opening scene-plate prompt enriched with authoritative [`WorldClock`] lighting and
/// budgeted via [`PromptBudgetConfig`] (`ALPHA-134`, `ALPHA-156`).
pub(in crate::narrative) fn build_opening_plate_prompt_with_clock(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
    world_clock: Option<&WorldClock>,
) -> String {
    let style = BriefStyle::default();
    let place = location.trim();
    let mood = atmosphere.trim();
    let mut camera_style = format!(
        "Camera & framing: {}. {} {place}.",
        CameraShot::EstablishingWide.lens_spec(),
        style.direction
    );
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }
    let cast_manifest = format_heroes_manifest(heroes, None, MAXIMUM_HERO_INLINE_CHARS);
    let house_closing = format_house_closing(&style, false);
    let sections = ScenePromptSections {
        camera_style,
        action_staging: mood.to_owned(),
        cast_manifest,
        room_geometry: String::new(),
        state_changes: String::new(),
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

/// Builds an in-play turn scene-plate prompt using DungeonFlux's house style and requested
/// [`CameraShot`]. When `editing_base` is true, instructs the model to re-frame the exact same
/// room from a fresh camera angle for visual continuity without static duplication.
#[cfg(test)]
pub(in crate::narrative) fn build_turn_plate_prompt(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    build_turn_plate_prompt_with_conditions(
        location,
        visual_prompt,
        heroes,
        &[],
        &BTreeMap::new(),
        editing_base,
        camera_shot,
    )
}

/// Builds an in-play turn scene-plate prompt while also injecting active NPC `visual_condition`
/// wear clauses for unblueprinted rooms (`ALPHA-141`).
#[cfg(test)]
pub(in crate::narrative) fn build_turn_plate_prompt_with_conditions(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    npc_conditions: &BTreeMap<String, String>,
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    build_turn_plate_prompt_with_context(TurnPlatePromptInput {
        location,
        visual_prompt,
        heroes,
        scene_npcs,
        npc_conditions,
        editing_base,
        camera_shot,
        world_clock: None,
        cast_sheet_tags: None,
    })
}

/// Full structured inputs for [`build_turn_plate_prompt_with_context`] (`ALPHA-134`, `ALPHA-156`).
pub(in crate::narrative) struct TurnPlatePromptInput<'a> {
    pub(in crate::narrative) location: &'a str,
    pub(in crate::narrative) visual_prompt: &'a str,
    pub(in crate::narrative) heroes: &'a [SeatedHeroVisual],
    pub(in crate::narrative) scene_npcs: &'a [SceneNpc],
    pub(in crate::narrative) npc_conditions: &'a BTreeMap<String, String>,
    pub(in crate::narrative) editing_base: bool,
    pub(in crate::narrative) camera_shot: CameraShot,
    pub(in crate::narrative) world_clock: Option<&'a WorldClock>,
    pub(in crate::narrative) cast_sheet_tags: Option<&'a BTreeMap<String, String>>,
}

/// Builds a budgeted turn scene-plate prompt with [`WorldClock`] lighting, cast-sheet tags,
/// active NPC/hero visual conditions, and guaranteed section floors (`ALPHA-134`, `ALPHA-156`).
pub(in crate::narrative) fn build_turn_plate_prompt_with_context(
    input: TurnPlatePromptInput<'_>,
) -> String {
    let TurnPlatePromptInput {
        location,
        visual_prompt,
        heroes,
        scene_npcs,
        npc_conditions,
        editing_base,
        camera_shot,
        world_clock,
        cast_sheet_tags,
    } = input;
    let style = BriefStyle::default();
    let place = location.trim();
    let detail = truncate_at_word_boundary(visual_prompt.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let mut camera_style = if editing_base {
        format!(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: {}. Edit this picture of {place} to show the next beat while \
             keeping the same room, architecture, lighting, and people consistent. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    } else {
        format!(
            "Camera & framing: {}. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    };
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let action_staging = if detail.is_empty() {
        String::new()
    } else if detail.ends_with('.') {
        format!("Current action: {detail}")
    } else {
        format!("Current action: {detail}.")
    };

    let mut cast_parts = Vec::new();
    let mut has_npc_condition = false;
    let visible_npcs: Vec<String> = scene_npcs
        .iter()
        .filter_map(|npc| {
            let condition = npc_condition_for(&npc.name, npc_conditions);
            let tag = cast_tag_for_npc(&npc.name, cast_sheet_tags);
            let has_look = !npc.look.trim().is_empty();
            if condition.is_none() && tag.is_none() && !has_look {
                return None;
            }
            let raw_look = npc_look_with_profile(
                &npc.look,
                Some(npc.voice_gender.key()),
                Some(npc.voice_age.key()),
            );
            let look = truncate_at_word_boundary(&raw_look, MAXIMUM_HERO_INLINE_CHARS);
            let prefix = tag.map_or_else(String::new, |t| format!("{t} "));
            match condition {
                Some(cond) => {
                    has_npc_condition = true;
                    Some(format!("{prefix}{look}{NPC_VISUAL_CONDITION_CLAUSE}{cond}"))
                }
                None => Some(format!("{prefix}{look}")),
            }
        })
        .collect();
    if !visible_npcs.is_empty() {
        let heading = if has_npc_condition {
            "Visible NPCs and physical conditions"
        } else {
            "Visible NPCs"
        };
        cast_parts.push(format!("{heading}: {}.", visible_npcs.join("; ")));
    }
    let hero_cap = per_character_budget_chars(1_200, 64, heroes.len().clamp(1, 6))
        .clamp(60, MAXIMUM_HERO_INLINE_CHARS);
    let heroes_line = format_heroes_manifest(heroes, cast_sheet_tags, hero_cap);
    if !heroes_line.is_empty() {
        cast_parts.push(heroes_line);
    }

    let has_cast_sheet = cast_sheet_tags.is_some_and(|tags| !tags.is_empty());
    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: cast_parts.join(" "),
        room_geometry: String::new(),
        state_changes: String::new(),
        house_closing: format_house_closing(&style, has_cast_sheet),
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

fn npc_condition_for(npc_name: &str, npc_conditions: &BTreeMap<String, String>) -> Option<String> {
    let slug = Speech::npc_voice_slug(npc_name)?;
    let raw = npc_conditions.get(&slug)?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(truncate_chars(raw, MAXIMUM_VISUAL_CONDITION_CHARS))
}

/// Prefixes an NPC's visual description with an explicit gender and age presentation derived
/// strictly from closed `voice_gender` and `voice_age` keys (`ALPHA-085`, `ALPHA-124`).
pub(super) fn npc_look_with_profile(
    look: &str,
    voice_gender: Option<&str>,
    voice_age: Option<&str>,
) -> String {
    let trimmed = look.trim();
    let gender = voice_gender.map(|g| g.trim().to_ascii_lowercase());
    let age = voice_age.map(|a| a.trim().to_ascii_lowercase());
    let label = match (gender.as_deref(), age.as_deref()) {
        (Some("female"), Some("child")) => Some("young girl"),
        (Some("male"), Some("child")) => Some("young boy"),
        (_, Some("child")) => Some("young child"),
        (Some("female"), Some("elder")) => Some("elderly woman"),
        (Some("male"), Some("elder")) => Some("elderly man"),
        (_, Some("elder")) => Some("elderly figure"),
        (Some("female"), _) => Some("woman"),
        (Some("male"), _) => Some("man"),
        _ => None,
    };
    match (label, trimmed.is_empty()) {
        (Some(presentation), true) => format!("a {presentation}"),
        (Some(presentation), false) => format!("{presentation}, {trimmed}"),
        (None, true) => "a figure".to_owned(),
        (None, false) => trimmed.to_owned(),
    }
}

/// Inputs for [`build_room_plate_prompt_with_context`] (`ALPHA-141`).
pub(in crate::narrative) struct RoomPlatePromptInput<'a> {
    pub(in crate::narrative) place_name: &'a str,
    pub(in crate::narrative) blueprint: &'a RoomBlueprint,
    pub(in crate::narrative) room_state: &'a RoomState,
    pub(in crate::narrative) visual_beat: &'a str,
    pub(in crate::narrative) heroes: &'a [SeatedHeroVisual],
    pub(in crate::narrative) npc_conditions: &'a BTreeMap<String, String>,
    pub(in crate::narrative) editing_base: bool,
    pub(in crate::narrative) camera_shot: CameraShot,
}

/// Deterministically builds a scene-plate prompt grounded in a place's locked [`RoomBlueprint`],
/// persistent [`RoomState`], and active [`CameraShot`] (`ALPHA-062`, `ALPHA-063`, `ALPHA-068`,
/// `ALPHA-071`, `ALPHA-091`, `ALPHA-122`, `ALPHA-123`).
#[cfg(test)]
pub(in crate::narrative) fn build_room_plate_prompt(
    place_name: &str,
    blueprint: &RoomBlueprint,
    room_state: &RoomState,
    visual_beat: &str,
    heroes: &[SeatedHeroVisual],
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    let empty_conditions = BTreeMap::new();
    build_room_plate_prompt_with_conditions(RoomPlatePromptInput {
        place_name,
        blueprint,
        room_state,
        visual_beat,
        heroes,
        npc_conditions: &empty_conditions,
        editing_base,
        camera_shot,
    })
}

/// Room-blueprint scene-plate prompt builder that also injects persistent NPC `visual_condition`
/// wear clauses on top of matching occupants' descriptions (`ALPHA-141`).
#[cfg(test)]
pub(in crate::narrative) fn build_room_plate_prompt_with_conditions(
    input: RoomPlatePromptInput<'_>,
) -> String {
    build_room_plate_prompt_with_context(input, None, None)
}

/// Full room-blueprint scene-plate prompt composer powered by [`PromptBudgetConfig`],
/// [`WorldClock`] lighting, and optional composite Cast Sheet positional tags (`ALPHA-134`,
/// `ALPHA-156`).
pub(in crate::narrative) fn build_room_plate_prompt_with_context(
    input: RoomPlatePromptInput<'_>,
    world_clock: Option<&WorldClock>,
    cast_sheet_tags: Option<&BTreeMap<String, String>>,
) -> String {
    let RoomPlatePromptInput {
        place_name,
        blueprint,
        room_state,
        visual_beat,
        heroes,
        npc_conditions,
        editing_base,
        camera_shot,
    } = input;
    let style = BriefStyle::default();
    let place = place_name.trim();
    let mut camera_style = if editing_base {
        format!(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: {}. Edit this picture of {place} to show the next beat while \
             preserving the exact room architecture, exits, lighting, furniture zones, and \
             people: {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    } else {
        format!(
            "Camera & framing: {}. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    };
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let zone_label = |zone_id: &str| -> String {
        blueprint
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)
            .map_or_else(
                || zone_id.to_owned(),
                |zone| format!("{} ({})", zone.name.trim(), zone.screen_position.key()),
            )
    };

    let mut occupant_anchors: Vec<String> = Vec::new();
    let mut active_zone_ids: Vec<&str> = Vec::new();
    for occ in &room_state.occupants {
        let anchor = zone_label(&occ.zone_id);
        if !anchor.is_empty() && !occupant_anchors.contains(&anchor) {
            occupant_anchors.push(anchor);
        }
        if !active_zone_ids.contains(&occ.zone_id.as_str()) {
            active_zone_ids.push(occ.zone_id.as_str());
        }
    }
    if let PartyStaging::InZone { zone_id, .. } = &room_state.party_staging
        && !active_zone_ids.contains(&zone_id.as_str())
    {
        active_zone_ids.push(zone_id.as_str());
    }

    let mut action_staging = String::new();
    let beat = truncate_at_word_boundary(visual_beat.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    if !beat.is_empty() {
        action_staging.push_str("Current action: ");
        action_staging.push_str(&beat);
        if !beat.ends_with('.') {
            action_staging.push('.');
        }
        action_staging.push(' ');
    }
    match &room_state.party_staging {
        PartyStaging::Threshold { entrance } => {
            action_staging
                .push_str("Party staging: standing on foot together at the entrance threshold (");
            action_staging.push_str(entrance.trim());
            if occupant_anchors.is_empty() {
                action_staging.push_str(
                    "), never seated at a table, facing inward with gaze focused on the room's \
                     central focal point and current action before moving inward.",
                );
            } else {
                action_staging.push_str(
                    "), never seated at a table, facing inward with gaze locked on the active \
                     occupants at ",
                );
                action_staging.push_str(&occupant_anchors.join(", "));
                action_staging.push_str(" and the current action before moving inward.");
            }
        }
        PartyStaging::InZone { zone_id, posture } => {
            let trimmed_posture = posture.trim();
            if trimmed_posture.is_empty() {
                action_staging.push_str("Party staging: standing on foot at ");
                action_staging.push_str(&zone_label(zone_id));
                action_staging.push_str(", never seated at a table");
            } else {
                action_staging.push_str("Party staging: at ");
                action_staging.push_str(&zone_label(zone_id));
                action_staging.push_str(" (");
                action_staging.push_str(trimmed_posture);
                action_staging.push(')');
            }
            if occupant_anchors.is_empty() {
                action_staging.push_str(", facing the active focal point of the current action.");
            } else {
                action_staging.push_str(", oriented toward the active occupants at ");
                action_staging.push_str(&occupant_anchors.join(", "));
                action_staging.push_str(" and the current action.");
            }
        }
        PartyStaging::ForcedEvent { description } => {
            action_staging.push_str("Party staging: ");
            action_staging.push_str(description.trim().trim_end_matches('.'));
            action_staging.push_str(", all eyes snapped toward the sudden threat or focal action.");
        }
    }

    let has_cast_sheet = cast_sheet_tags.is_some_and(|tags| !tags.is_empty());
    let house_closing = format_house_closing(&style, has_cast_sheet);
    let remaining_after_core = MAXIMUM_SCENE_PROMPT_CHARS
        .saturating_sub(camera_style.trim().chars().count().min(1_080))
        .saturating_sub(house_closing.trim().chars().count())
        .saturating_sub(5);
    let action_floor_est = action_staging
        .trim()
        .chars()
        .count()
        .min(620)
        .min(remaining_after_core * 45 / 100);
    let cast_budget = (remaining_after_core.saturating_sub(action_floor_est) * 85 / 100).min(1_250);

    let hero_count = heroes.len().min(6);
    let total_cast = hero_count + room_state.occupants.len();
    let mut fixed_cast_overhead = 0_usize;
    if !room_state.occupants.is_empty() {
        fixed_cast_overhead += 135; // "Room occupants: . Visible heroes and occupants hold..."
        for occ in &room_state.occupants {
            fixed_cast_overhead += 10 + zone_label(&occ.zone_id).chars().count();
            if !occ.activity.trim().is_empty() {
                fixed_cast_overhead += 3 + occ.activity.trim().chars().count();
            }
            if let Some(tag) = cast_tag_for_npc(&occ.name, cast_sheet_tags) {
                fixed_cast_overhead += tag.chars().count() + 1;
            }
            if let Some(condition) = npc_condition_for(&occ.name, npc_conditions) {
                fixed_cast_overhead += 96 + condition.chars().count();
            }
        }
    }
    if hero_count > 0 {
        fixed_cast_overhead += 24; // "People in the scene: ."
        for hero in heroes.iter().take(6) {
            fixed_cast_overhead += 14; // "a person (); "
            if let Some(tag) = cast_sheet_tags.and_then(|tags| tags.get(&hero.persona_id)) {
                fixed_cast_overhead += tag.chars().count() + 1;
            }
            if let Some(cond) = hero
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
            {
                fixed_cast_overhead +=
                    98 + cond.chars().count().min(MAXIMUM_VISUAL_CONDITION_CHARS);
            }
        }
    }
    let per_char_desc_cap = if total_cast > 0 {
        per_character_budget_chars(cast_budget, fixed_cast_overhead, total_cast)
            .clamp(18, MAXIMUM_HERO_INLINE_CHARS)
    } else {
        MAXIMUM_HERO_INLINE_CHARS
    };

    let mut cast_parts = Vec::new();
    if !room_state.occupants.is_empty() {
        let figures: Vec<String> = room_state
            .occupants
            .iter()
            .map(|occ| {
                let raw_look = npc_look_with_profile(
                    &occ.look,
                    occ.voice_gender.as_deref(),
                    occ.voice_age.as_deref(),
                );
                let look = truncate_at_word_boundary(&raw_look, per_char_desc_cap);
                let anchor = zone_label(&occ.zone_id);
                let activity = occ.activity.trim();
                let prefix = cast_tag_for_npc(&occ.name, cast_sheet_tags)
                    .map_or_else(String::new, |tag| format!("{tag} "));
                let mut figure = if activity.is_empty() {
                    format!("{prefix}{look} at {anchor}")
                } else {
                    format!("{prefix}{look} at {anchor} ({activity})")
                };
                if let Some(condition) = npc_condition_for(&occ.name, npc_conditions) {
                    figure.push_str(NPC_VISUAL_CONDITION_CLAUSE);
                    figure.push_str(&condition);
                }
                figure
            })
            .collect();
        cast_parts.push(format!(
            "Room occupants: {}. Visible heroes and occupants hold coherent mutual eye-lines \
             focused on the active exchange or focal action.",
            figures.join("; ")
        ));
    }
    let heroes_line = format_heroes_manifest(heroes, cast_sheet_tags, per_char_desc_cap);
    if !heroes_line.is_empty() {
        cast_parts.push(heroes_line);
    }

    let room_geometry = format_room_blueprint_geometry(blueprint, Some(&active_zone_ids));
    let state_changes = format_state_changes(room_state);

    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: cast_parts.join(" "),
        room_geometry,
        state_changes,
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

/// Formats locked [`RoomBlueprint`] architectural fields, optionally prioritizing `active_zone_ids`
/// ahead of unoccupied background zones.
fn format_room_blueprint_geometry(
    blueprint: &RoomBlueprint,
    active_zone_ids: Option<&[&str]>,
) -> String {
    let mut room_parts = Vec::new();
    if !blueprint.architecture.trim().is_empty() {
        room_parts.push(format!("Architecture: {}.", blueprint.architecture.trim()));
    }
    if !blueprint.lighting.trim().is_empty() {
        room_parts.push(format!("Lighting: {}.", blueprint.lighting.trim()));
    }
    if !blueprint.palette.trim().is_empty() {
        room_parts.push(format!(
            "Materials and tones: {}.",
            blueprint.palette.trim()
        ));
    }
    if !blueprint.entry_threshold.trim().is_empty() {
        room_parts.push(format!(
            "Entry threshold: {}.",
            blueprint.entry_threshold.trim()
        ));
    }
    if !blueprint.zones.is_empty() {
        let mut ordered_zones: Vec<&crate::world::atlas::RoomZone> = blueprint
            .zones
            .iter()
            .take(MAXIMUM_ZONES_PER_ROOM)
            .collect();
        if let Some(active_ids) = active_zone_ids {
            // Prioritize occupied zones and the active party zone ahead of empty background zones.
            ordered_zones.sort_by_key(|zone| usize::from(!active_ids.contains(&zone.id.as_str())));
        }
        let zones: Vec<String> = ordered_zones
            .into_iter()
            .map(|zone| {
                let desc = zone.description.trim();
                if desc.is_empty() {
                    format!("{} ({})", zone.name.trim(), zone.screen_position.key())
                } else {
                    format!(
                        "{} ({}): {desc}",
                        zone.name.trim(),
                        zone.screen_position.key()
                    )
                }
            })
            .collect();
        room_parts.push(format!("Layout zones: {}.", zones.join("; ")));
    }
    if !blueprint.discovered_features.is_empty() {
        let features: Vec<&str> = blueprint
            .discovered_features
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|feature| !feature.is_empty())
            .collect();
        if !features.is_empty() {
            room_parts.push(format!(
                "Discovered room features: {}.",
                features.join("; ")
            ));
        }
    }
    room_parts.join(" ")
}

fn format_state_changes(room_state: &RoomState) -> String {
    if room_state.state_changes.is_empty() {
        return String::new();
    }
    let newest_first: Vec<&str> = room_state
        .state_changes
        .iter()
        .rev()
        .map(String::as_str)
        .collect();
    format!("Persistent room changes: {}.", newest_first.join("; "))
}

fn build_budget_config(sections: &ScenePromptSections) -> PromptBudgetConfig {
    let camera_len = sections.camera_style.trim().chars().count().min(1_080);
    let closing_len = sections.house_closing.trim().chars().count();
    let sep_reserve = 5_usize;
    let remaining = MAXIMUM_SCENE_PROMPT_CHARS
        .saturating_sub(camera_len)
        .saturating_sub(closing_len)
        .saturating_sub(sep_reserve);

    let action_need = sections.action_staging.trim().chars().count();
    let cast_need = sections.cast_manifest.trim().chars().count();
    let action_floor = action_need.min(620).min(remaining * 45 / 100);
    let after_action = remaining.saturating_sub(action_floor);
    let cast_floor = cast_need.min(1_250).min(after_action * 85 / 100);
    let after_cast = after_action.saturating_sub(cast_floor);
    let room_floor = (after_cast * 70 / 100).min(660);
    let state_floor = after_cast.saturating_sub(room_floor).min(260);

    PromptBudgetConfig {
        maximum_chars: MAXIMUM_SCENE_PROMPT_CHARS,
        camera_style_floor_chars: camera_len,
        action_staging_floor_chars: action_floor,
        action_staging_ceiling_chars: action_floor.max(640),
        cast_manifest_floor_chars: cast_floor,
        cast_manifest_ceiling_chars: cast_floor.max(1_500),
        room_geometry_floor_chars: room_floor,
        room_geometry_ceiling_chars: room_floor.max(900),
        state_changes_floor_chars: state_floor,
        state_changes_ceiling_chars: state_floor.max(300),
        house_closing_floor_chars: closing_len,
    }
}

fn cast_tag_for_npc<'a>(
    npc_name: &str,
    cast_sheet_tags: Option<&'a BTreeMap<String, String>>,
) -> Option<&'a str> {
    let tags = cast_sheet_tags?;
    let slug = Speech::npc_voice_slug(npc_name)?;
    tags.get(&slug).map(String::as_str)
}

fn format_heroes_manifest(
    heroes: &[SeatedHeroVisual],
    cast_sheet_tags: Option<&BTreeMap<String, String>>,
    desc_cap: usize,
) -> String {
    if heroes.is_empty() {
        return String::new();
    }
    let figures: Vec<String> = heroes
        .iter()
        .take(6)
        .map(|hero| {
            let summary = truncate_at_word_boundary(hero.description.trim(), desc_cap);
            let prefix = cast_sheet_tags
                .and_then(|tags| tags.get(&hero.persona_id))
                .map_or_else(String::new, |tag| format!("{tag} "));
            match hero
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|cond| !cond.is_empty())
                .map(|cond| truncate_chars(cond, MAXIMUM_VISUAL_CONDITION_CHARS))
            {
                Some(condition) => format!(
                    "{prefix}a person ({summary}; CURRENT PHYSICAL CONDITION — visibly render on \
                     top of their locked reference face and clothing: {condition})"
                ),
                None => format!("{prefix}a person ({summary})"),
            }
        })
        .collect();
    format!("People in the scene: {}.", figures.join("; "))
}

fn format_house_closing(style: &BriefStyle, has_cast_sheet: bool) -> String {
    let mut closing = String::new();
    closing.push_str(HOUSE_EYE_LINE_DIRECTION);
    closing.push(' ');
    closing.push_str(HOUSE_POSTURE_DIRECTION);
    if has_cast_sheet {
        closing.push(' ');
        closing.push_str(CAST_SHEET_CLOSING_GUARD);
    }
    closing.push(' ');
    closing.push_str(&style.writing);
    closing.push(' ');
    closing.push_str(HOUSE_PHOTOREALISM_CLOSING);
    closing
}

fn push_unique_term(avoid: &mut Vec<String>, term: &str) {
    let cleaned = term.trim();
    if !cleaned.is_empty() && !avoid.iter().any(|item| item == cleaned) {
        avoid.push(cleaned.to_owned());
    }
}

pub(super) fn house_avoid_terms(with_cast_sheet: bool) -> Vec<String> {
    house_avoid_terms_for_strategy(
        with_cast_sheet,
        SceneVisualStrategy::FullScreenReference,
        None,
    )
}

pub(super) fn house_avoid_terms_for_strategy(
    with_cast_sheet: bool,
    strategy: SceneVisualStrategy,
    lua_avoid_terms: Option<&[String]>,
) -> Vec<String> {
    let mut avoid = BriefStyle::default().avoid;
    for extra in ["watermarks", "explicit content"] {
        push_unique_term(&mut avoid, extra);
    }
    if with_cast_sheet {
        for term in CAST_SHEET_AVOID_TERMS {
            push_unique_term(&mut avoid, term);
        }
    }
    if strategy.is_composition() {
        if let Some(terms) = lua_avoid_terms.filter(|terms| !terms.is_empty()) {
            for term in terms {
                push_unique_term(&mut avoid, term);
            }
        } else {
            for term in COMPOSITION_AVOID_TERMS {
                push_unique_term(&mut avoid, term);
            }
        }
    }
    avoid
}

/// Structured inputs for [`build_composition_background_prompt`] in
/// [`SceneVisualStrategy::Composition`] mode.
pub(in crate::narrative) struct BackgroundPlatePromptInput<'a> {
    pub(in crate::narrative) location: &'a str,
    pub(in crate::narrative) atmosphere: &'a str,
    pub(in crate::narrative) blueprint: Option<&'a RoomBlueprint>,
    pub(in crate::narrative) room_state: Option<&'a RoomState>,
    pub(in crate::narrative) camera_shot: CameraShot,
    pub(in crate::narrative) world_clock: Option<&'a WorldClock>,
    pub(in crate::narrative) pov_id: Option<&'a str>,
    pub(in crate::narrative) style_anchor: Option<&'a str>,
}

/// Queries hot-reloadable `prompts.lua` for the active empty-environment scene-plate direction.
/// Returns `None` when Lua is disabled, errors, or yields an empty direction (fail-closed fallback
/// to [`COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION`]).
pub(in crate::narrative) fn resolve_lua_scene_plate_direction(
    app: &AppState,
    location_id: &str,
    location_name: &str,
    world_clock: Option<&WorldClock>,
    is_indoor: bool,
) -> Option<String> {
    let input = df_roleplay_script::PromptPolicyInput {
        location_id: location_id.to_owned(),
        location_name: location_name.to_owned(),
        lighting_band: lighting_band_from_clock(world_clock),
        weather: world_clock
            .map(|clock| clock.weather.clone())
            .unwrap_or_default(),
        is_indoor,
        ..df_roleplay_script::PromptPolicyInput::default()
    };
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(Some(app), &input)
        .map(|policy| policy.scene_plate_direction.trim().to_owned())
        .filter(|dir| !dir.is_empty())
}

/// Queries hot-reloadable `prompts.lua` for custom composition avoidance terms.
pub(super) fn resolve_lua_scene_plate_avoid_terms(
    app: &AppState,
    place_id: &str,
    location: &str,
) -> Option<Vec<String>> {
    let policy_input = df_roleplay_script::PromptPolicyInput {
        location_id: place_id.to_owned(),
        location_name: location.to_owned(),
        ..df_roleplay_script::PromptPolicyInput::default()
    };
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(Some(app), &policy_input)
        .map(|policy| policy.scene_plate_avoid_terms)
        .filter(|terms| !terms.is_empty())
}

/// Builds an environment-only background plate prompt for [`SceneVisualStrategy::Composition`].
/// Explicitly omits all heroes, NPCs, party staging, and character eye-line/posture directives,
/// enforcing an empty architectural backdrop with open lower-mid foreground space for character
/// cutouts.
pub(in crate::narrative) fn build_composition_background_prompt(
    input: BackgroundPlatePromptInput<'_>,
) -> String {
    build_composition_background_prompt_with_direction(input, None)
}

/// Like [`build_composition_background_prompt`], but accepts an optional hot-reloaded direction
/// from `prompts.lua` (`scene_plate_direction`), falling back to
/// [`COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION`] when `None` or empty.
pub(in crate::narrative) fn build_composition_background_prompt_with_direction(
    input: BackgroundPlatePromptInput<'_>,
    lua_direction: Option<&str>,
) -> String {
    let empty_env_direction = lua_direction
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION);
    let style = BriefStyle::default();
    let place = input.location.trim();
    let mut camera_style = format!(
        "Camera & framing: {}. {} {place}.",
        input.camera_shot.lens_spec(),
        style.direction
    );
    if let Some(pov) = input.pov_id.map(str::trim).filter(|text| !text.is_empty()) {
        camera_style.push_str(" Camera POV: ");
        camera_style.push_str(pov);
        if !pov.ends_with('.') {
            camera_style.push('.');
        }
    }
    if let Some(anchor) = input
        .style_anchor
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        camera_style.push_str(" Visual style anchor: ");
        camera_style.push_str(anchor);
        if !anchor.ends_with('.') {
            camera_style.push('.');
        }
    }
    if let Some(clock) = input.world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let atmosphere = truncate_at_word_boundary(input.atmosphere.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let action_staging = if atmosphere.is_empty() {
        empty_env_direction.to_owned()
    } else if atmosphere.ends_with('.') {
        format!("Environment atmosphere: {atmosphere} {empty_env_direction}")
    } else {
        format!("Environment atmosphere: {atmosphere}. {empty_env_direction}")
    };

    let room_geometry = input
        .blueprint
        .map(|bp| format_room_blueprint_geometry(bp, None))
        .unwrap_or_default();
    let state_changes = input
        .room_state
        .map(format_state_changes)
        .unwrap_or_default();

    let house_closing = format!(
        "{empty_env_direction} {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    );
    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: String::new(),
        room_geometry,
        state_changes,
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

/// Structured inputs for [`build_beat_inset_prompt`].
pub(in crate::narrative) struct BeatInsetPromptInput<'a> {
    pub(in crate::narrative) location: &'a str,
    pub(in crate::narrative) visual_beat: &'a str,
    pub(in crate::narrative) camera_shot: CameraShot,
    pub(in crate::narrative) blueprint: Option<&'a RoomBlueprint>,
    pub(in crate::narrative) world_clock: Option<&'a WorldClock>,
    pub(in crate::narrative) focal_hero: Option<&'a SeatedHeroVisual>,
    pub(in crate::narrative) focal_npc: Option<&'a SceneNpc>,
}

/// Builds a concise, tightly framed `1:1` cinematic beat inset prompt focused strictly on the
/// beat's subject (speaker close-up, clue prop, or action clash) while matching the current room's
/// lighting and palette. Never embeds proper names or readable text.
pub(in crate::narrative) fn build_beat_inset_prompt(input: BeatInsetPromptInput<'_>) -> String {
    let style = BriefStyle::default();
    let place = input.location.trim();
    let beat = truncate_at_word_boundary(input.visual_beat.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let mut parts = vec![format!(
        "Tight 1:1 cinematic beat inset close-up panel. Camera & framing: {}. {} {place}.",
        input.camera_shot.lens_spec(),
        style.direction
    )];
    if let Some(clock) = input.world_clock {
        parts.push(clock.plate_time_weather_line());
    }
    if !beat.is_empty() {
        let end = if beat.ends_with('.') { "" } else { "." };
        parts.push(format!("Focused subject & beat: {beat}{end}"));
    }
    let mut subjects = Vec::new();
    if let Some(npc) = input.focal_npc {
        let look = npc_look_with_profile(
            &npc.look,
            Some(npc.voice_gender.key()),
            Some(npc.voice_age.key()),
        );
        subjects.push(truncate_at_word_boundary(&look, MAXIMUM_HERO_INLINE_CHARS));
    }
    if let Some(hero) = input.focal_hero {
        let desc = truncate_at_word_boundary(hero.description.trim(), MAXIMUM_HERO_INLINE_CHARS);
        if !desc.is_empty() {
            subjects.push(format!("a person ({desc})"));
        }
    }
    if !subjects.is_empty() {
        parts.push(format!("Focal figure(s): {}.", subjects.join("; ")));
    }
    if let Some(bp) = input.blueprint {
        let mut mood_bits = Vec::new();
        if !bp.lighting.trim().is_empty() {
            mood_bits.push(format!("Lighting: {}", bp.lighting.trim()));
        }
        if !bp.palette.trim().is_empty() {
            mood_bits.push(format!("Tones: {}", bp.palette.trim()));
        }
        if !mood_bits.is_empty() {
            parts.push(format!("{}.", mood_bits.join("; ")));
        }
    }
    parts.push(format!(
        "Single continuous close-up frame matching the room's natural lighting—never a collage, \
         border, or split panel. {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    ));
    truncate_at_word_boundary(&parts.join(" "), MAXIMUM_SCENE_PROMPT_CHARS)
}

/// Extracts a concise single-sentence caption pill for a beat inset panel.
pub(in crate::narrative) fn concise_inset_caption(
    visual_beat: &str,
    narration: &str,
) -> Option<String> {
    let source = if !visual_beat.trim().is_empty() {
        visual_beat.trim()
    } else {
        narration.trim()
    };
    if source.is_empty() {
        return None;
    }
    let first_sentence = source
        .split(['.', '!', '?'])
        .next()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(source);
    let clean = truncate_at_word_boundary(first_sentence, MAXIMUM_INSET_CAPTION_CHARS);
    (!clean.is_empty()).then_some(clean)
}

/// Builds a concise photorealistic 35mm live-action headshot prompt for an NPC using DungeonFlux's
/// house style, gender/age presentation, and Stripe AUP PG-13 safety (`ALPHA-113`, `ALPHA-124`).
/// Never embeds the NPC's proper name so zero signage or nameplates appear in the image.
pub(super) fn build_npc_portrait_prompt(npc: &SceneNpc) -> String {
    let style = BriefStyle::default();
    let subject = npc_look_with_profile(
        &npc.look,
        Some(npc.voice_gender.key()),
        Some(npc.voice_age.key()),
    );
    let prompt = format!(
        "Photorealistic live-action dark-fantasy 35mm film headshot portrait of {subject}, \
         head-and-shoulders framing at eye level on an 85mm cinema portrait lens at f/2.0 with \
         natural film grain and soft moody background falloff. Natural expression, realistic skin \
         pores and facial texture, authentic weathered leather/wool/linen period costume, zero \
         readable text, signs, or labels. {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    );
    truncate_chars(&prompt, MAXIMUM_SCENE_PROMPT_CHARS)
}

fn truncate_chars(text: &str, maximum_chars: usize) -> String {
    if text.chars().count() <= maximum_chars {
        return text.to_owned();
    }
    text.chars().take(maximum_chars).collect()
}
