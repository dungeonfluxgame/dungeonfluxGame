//! Live hero context hydration, seat resolution, armor checks, and scene creature lookup.

use std::sync::Arc;

use super::super::judge::stat_block_id;
use super::super::request::{CheckSheet, LiveCheckContext};
use crate::state::AppState;

/// Resolves a created/seated player hero's display name when no `personas/<id>.persona.json` file
/// exists (`ALPHA-044`). Returns `None` for non-hero characters so missing NPC personas still fail
/// explicitly.
pub(super) async fn fallback_hero_display_name(
    app: &AppState,
    character: &str,
    sheet: &CheckSheet,
) -> Option<String> {
    if let Ok(Some((_, hero))) = crate::persona::hero_look::seated_hero(app, character).await {
        let trimmed = hero.name.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
        return Some(sheet.id.clone());
    }
    if let Some(hero_id) = resolve_hero_id(app, character).await {
        if let Some(derived) = load_hero_sheet(app, hero_id) {
            let trimmed = derived.name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
        return Some(sheet.id.clone());
    }
    if character.starts_with("hero-") {
        return Some(sheet.id.clone());
    }
    None
}

/// The seat that plays `character`, when a seat does: its player rolls the dice. A seat book that
/// cannot be read is recorded and the host rolls.
pub(in crate::persona::check) async fn rolling_seat(
    app: &AppState,
    character: &str,
) -> Option<(u64, u64)> {
    match crate::persona::hero_look::seated_hero(app, character).await {
        Ok(seated) => seated.map(|(seat, hero)| (seat, hero.id)),
        Err(error) => {
            app.record_line(format!(
                "CHECK seat_unavailable character={character} error={}",
                error.key()
            ));
            None
        }
    }
}

/// Loads the derived `HeroSheet` for `hero_id` from `players/creation.json` when built.
fn load_hero_sheet(app: &AppState, hero_id: u64) -> Option<df_rules::hero::HeroSheet> {
    let path = app.players_dir().join("creation.json");
    let bytes = std::fs::read(path).ok()?;
    let table: df_table::creation::CreationTable = serde_json::from_slice(&bytes).ok()?;
    let build = table.build_of(hero_id)?;
    crate::creation::HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok()
}

/// Resolves the hero id for `character` (either a seated hero or a `hero-<id>` built hero).
async fn resolve_hero_id(app: &AppState, character: &str) -> Option<u64> {
    if let Some((_, hero)) = rolling_seat(app, character).await {
        return Some(hero);
    }
    if let Some(summary) = crate::creation::hero_summary(app, character)
        .await
        .ok()
        .flatten()
    {
        return Some(summary.hero_id);
    }
    character
        .strip_prefix("hero-")
        .and_then(|id| id.parse::<u64>().ok())
}

/// Hydrates live `LiveCheckContext` (from live `HeroVitals` + `BagView` + `HeroSheet`) and
/// reports whether the hero carries non-proficient armor in their live bag (SRD 5.2.1 p. 92).
pub(in crate::persona::check) async fn hydrate_live_context(
    app: &AppState,
    character: &str,
) -> (Option<LiveCheckContext>, bool) {
    let Some(hero_id) = resolve_hero_id(app, character).await else {
        return (None, false);
    };
    let owner = crate::creation::rules::sheet_id(hero_id);
    let sheet = load_hero_sheet(app, hero_id);
    let vitals = crate::creation::hero_vitals(app, hero_id)
        .await
        .ok()
        .flatten();
    let bag = crate::world::inventory::bag_view(app, &owner).await.ok();
    if sheet.is_none() && vitals.is_none() && bag.is_none() {
        return (None, false);
    }
    let non_proficient_armor = match (&bag, &sheet) {
        (Some(bag), Some(sheet)) => {
            crate::rules_gate::non_proficient_armor_in_bag(bag, &sheet.armor_training).is_some()
        }
        _ => false,
    };
    let inventory = bag
        .as_ref()
        .map(|bag| {
            bag.lines
                .iter()
                .filter(|line| line.count > 0)
                .map(|line| line.item.clone())
                .collect()
        })
        .unwrap_or_default();
    let spells = sheet
        .as_ref()
        .and_then(|sheet| sheet.spellcasting.as_ref())
        .map(|casting| {
            casting
                .spells
                .iter()
                .filter(|spell| spell.prepared || spell.level == 0 || spell.ritual)
                .map(|spell| spell.id.to_owned())
                .collect()
        })
        .unwrap_or_default();
    let spell_slots = vitals
        .as_ref()
        .map(|vitals| {
            vitals
                .spell_slots
                .iter()
                .map(|slots| (slots.level, slots.left))
                .collect()
        })
        .unwrap_or_default();
    let context = LiveCheckContext {
        strength_score: sheet.as_ref().map(|sheet| sheet.ability_scores.strength),
        base_speed_ft: sheet.as_ref().and_then(|sheet| sheet.speed_feet),
        fly_speed_ft: 0,
        exhaustion: vitals.as_ref().map_or(0, |vitals| vitals.exhaustion),
        inventory,
        spells,
        spell_slots,
        social_target_id: None,
        social_target_attitude: None,
        social_target_int: None,
        social_topic: None,
    };
    (Some(context), non_proficient_armor)
}

/// Whether `character` currently carries armor they lack training in (SRD 5.2.1 p. 92).
pub(in crate::persona::check) async fn hero_has_non_proficient_armor(
    app: &AppState,
    character: &str,
) -> bool {
    let Some(hero_id) = resolve_hero_id(app, character).await else {
        return false;
    };
    let Some(sheet) = load_hero_sheet(app, hero_id) else {
        return false;
    };
    let owner = crate::creation::rules::sheet_id(hero_id);
    let Ok(bag) = crate::world::inventory::bag_view(app, &owner).await else {
        return false;
    };
    crate::rules_gate::non_proficient_armor_in_bag(&bag, &sheet.armor_training).is_some()
}

/// SRD stat-block ids of non-hero creatures currently present in the active scene (from the shown
/// scene's cast and active place's stall keepers), mapped to exact catalog ids or `"commoner"`.
pub(in crate::persona::check) async fn scene_creatures_here(
    app: &Arc<AppState>,
    character: &str,
) -> Vec<String> {
    let mut creatures = Vec::new();
    for id in crate::seat_pages::listener_ids(app).await {
        if id == character || id.starts_with("hero-") {
            continue;
        }
        let normalized = id.replace('_', "-");
        let stat_id = stat_block_id(&normalized)
            .or_else(|| stat_block_id(&id))
            .unwrap_or(df_rules::SCENE_COMMONER.id);
        let owned = stat_id.to_owned();
        if !creatures.contains(&owned) {
            creatures.push(owned);
        }
    }
    creatures
}
