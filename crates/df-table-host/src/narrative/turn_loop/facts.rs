//! Party hero snapshot collection and Pass-1 Storyteller turn-facts assembly.

use crate::creation::{HeroMagicSnapshot, collect_hero_magic_facts};
use crate::narrative::SessionZeroConstraints;
use crate::narrative::engine_v2::HeroSnapshot;
use crate::narrative::scene_plate::CameraShot;
use crate::narrative::story_spine::{
    MAXIMUM_PROMPT_HERO_DEEDS, PacingDirective, StorySpineState, build_action_history_lines,
    build_character_ledger_json,
};
use crate::seat::book::Book;
use crate::seat::talk::SavedLine;
use crate::speech::Speech;
use crate::state::AppState;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::card_history::{attach_previous_suggested_labels, parse_admin_directive};
use super::clues::MAXIMUM_PROMPT_ACTIVE_LEADS;
use super::inventory_spells::attach_timed_spell_facts;
use super::prompts::DEFAULT_SPEAKER;
use super::speech_timing::{hero_presentation_and_pronouns, presentation_and_pronouns_from_raw};
use super::{DmLoopState, IncomingAction, MAXIMUM_TRANSCRIPT_TURNS};

#[derive(Debug, Clone, Default)]
pub(in crate::narrative) struct PartyHeroSnapshot {
    pub(in crate::narrative) seat: u64,
    pub(in crate::narrative) name: String,
    pub(in crate::narrative) species: String,
    pub(in crate::narrative) class: String,
    pub(in crate::narrative) level: u8,
    pub(in crate::narrative) hp: Option<u32>,
    pub(in crate::narrative) max_hp: Option<u32>,
    pub(in crate::narrative) armor_class: Option<i16>,
    pub(in crate::narrative) backstory: String,
    pub(in crate::narrative) presentation: Option<String>,
    pub(in crate::narrative) pronouns: String,
    pub(in crate::narrative) magic: Option<HeroMagicSnapshot>,
    pub(in crate::narrative) ability_modifiers: BTreeMap<String, i8>,
    pub(in crate::narrative) proficient_skills: Vec<String>,
    pub(in crate::narrative) inventory: Vec<String>,
    pub(in crate::narrative) coins_gp: Option<u32>,
}

impl PartyHeroSnapshot {
    pub(super) fn effective_pronouns(&self) -> &str {
        let trimmed = self.pronouns.trim();
        if trimmed.is_empty() {
            presentation_and_pronouns_from_raw(self.presentation.as_deref()).1
        } else {
            trimmed
        }
    }

    pub(in crate::narrative) fn to_v2_hero_snapshot(&self) -> HeroSnapshot {
        HeroSnapshot {
            seat: self.seat,
            id: format!("hero:seat_{}", self.seat),
            name: self.name.clone(),
            species: self.species.clone(),
            class: self.class.clone(),
            level: self.level.max(1),
            hp: self.magic.as_ref().map(|m| m.current_hp).or(self.hp),
            max_hp: self.magic.as_ref().map(|m| m.max_hp).or(self.max_hp),
            armor_class: self.armor_class,
            ability_modifiers: self.ability_modifiers.clone(),
            proficient_skills: self.proficient_skills.clone(),
            inventory: self.inventory.clone(),
            coins_gp: self.coins_gp,
            backstory: self.backstory.clone(),
            visual_condition: None,
        }
    }
}

pub(super) async fn active_seat_ids(app: &AppState) -> Vec<u64> {
    let Ok(mut open) = app.seats().open().await else {
        return Vec::new();
    };
    let mut needs_save = false;
    let bindings: Vec<(u64, String)> = open
        .books()
        .records()
        .iter()
        .filter(|record| record.persona.is_none())
        .map(|record| {
            let persona = record.hero.map_or_else(
                || format!("seat-{}", record.seat),
                |hero_id| format!("hero-{hero_id}"),
            );
            (record.seat, persona)
        })
        .collect();
    for (seat, persona) in bindings {
        if open.books().bind_persona(seat, Some(&persona)).is_ok() {
            needs_save = true;
        }
    }
    if needs_save {
        // Best-effort save for mid-game joiner persona binding.
        let _ = open.save(Book::Seats).await;
    }
    let mut ids: Vec<u64> = open
        .books()
        .records()
        .iter()
        .map(|record| record.seat)
        .collect();
    ids.sort_unstable();
    ids
}

pub(in crate::narrative) async fn collect_party_snapshot(app: &AppState) -> Vec<PartyHeroSnapshot> {
    struct RawSeatHero {
        seat: u64,
        hero_id: Option<u64>,
        persona: String,
        name: String,
        species: String,
        class: String,
        backstory: String,
        presentation: Option<String>,
        pronouns: String,
    }

    let raw_seats: Vec<RawSeatHero> = {
        let Ok(mut open) = app.seats().open().await else {
            return Vec::new();
        };
        let books = open.books();
        let mut records = books.records().to_vec();
        records.sort_by_key(|record| record.seat);
        records
            .into_iter()
            .map(|record| {
                let persona = record.persona.clone().unwrap_or_else(|| {
                    record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    )
                });
                match record.hero.and_then(|hero_id| books.hero(hero_id)) {
                    Some(hero) => {
                        let (presentation, pronouns) =
                            hero_presentation_and_pronouns(hero.look.as_ref());
                        RawSeatHero {
                            seat: record.seat,
                            hero_id: record.hero,
                            persona,
                            name: hero.name.clone(),
                            species: hero.species.clone(),
                            class: hero.class.clone(),
                            backstory: hero.backstory.public_story_lines().join(" "),
                            presentation: presentation.map(str::to_owned),
                            pronouns: pronouns.to_owned(),
                        }
                    }
                    None => RawSeatHero {
                        seat: record.seat,
                        hero_id: record.hero,
                        persona,
                        name: record.name.clone(),
                        species: "human".to_owned(),
                        class: "adventurer".to_owned(),
                        backstory: String::new(),
                        presentation: None,
                        pronouns: "they/them".to_owned(),
                    },
                }
            })
            .collect()
    };

    let hero_ids: Vec<u64> = raw_seats.iter().filter_map(|raw| raw.hero_id).collect();
    let magic_facts = collect_hero_magic_facts(app, &hero_ids).await;
    let world_snapshot = app.world_book().snapshot();

    let mut party = Vec::with_capacity(raw_seats.len());
    for raw in raw_seats {
        let summary = crate::creation::hero_summary(app, &raw.persona)
            .await
            .ok()
            .flatten();
        let sheet_view = crate::creation::hero_sheet(app, raw.seat)
            .await
            .ok()
            .flatten();
        let magic = raw.hero_id.and_then(|id| magic_facts.get(&id).cloned());
        let level = sheet_view
            .as_ref()
            .map(|sheet| sheet.level.max(1))
            .or_else(|| magic.as_ref().map(|m| m.hit_dice_max.max(1)))
            .unwrap_or(1);
        let ability_modifiers: BTreeMap<String, i8> = sheet_view
            .as_ref()
            .map(|sheet| {
                sheet
                    .abilities
                    .iter()
                    .map(|ab| (ab.key.clone(), ab.modifier))
                    .collect()
            })
            .unwrap_or_default();
        let proficient_skills: Vec<String> = sheet_view
            .as_ref()
            .map(|sheet| {
                sheet
                    .skills
                    .iter()
                    .filter(|sk| sk.source.is_some() || sk.expertise)
                    .map(|sk| format!("{} ({:+})", sk.name, sk.bonus))
                    .collect()
            })
            .unwrap_or_default();
        let mut inventory: Vec<String> = world_snapshot
            .inventories
            .get(&raw.persona)
            .map(|inv| {
                inv.items
                    .iter()
                    .filter(|item| item.count > 0)
                    .map(|item| {
                        if item.count > 1 {
                            format!("{} x{}", item.name, item.count)
                        } else {
                            item.name.clone()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if inventory.is_empty()
            && let Some(sheet) = &sheet_view
        {
            inventory = sheet.equipment.clone();
        }
        let coins_gp = world_snapshot
            .inventories
            .get(&raw.persona)
            .and_then(|inv| crate::world::inventory::purse_cp(&raw.persona, &inv.items).ok())
            .map(|cp| u32::try_from(cp / 100).unwrap_or(u32::MAX))
            .or_else(|| sheet_view.as_ref().map(|sheet| sheet.coins_gp));

        party.push(PartyHeroSnapshot {
            seat: raw.seat,
            name: raw.name,
            species: raw.species,
            class: raw.class,
            level,
            hp: magic
                .as_ref()
                .map(|m| m.current_hp)
                .or_else(|| summary.map(|sheet| sheet.current_hp)),
            max_hp: magic
                .as_ref()
                .map(|m| m.max_hp)
                .or_else(|| summary.map(|sheet| sheet.max_hp)),
            armor_class: summary.map(|sheet| sheet.armor_class),
            backstory: raw.backstory,
            presentation: raw.presentation,
            pronouns: raw.pronouns,
            magic,
            ability_modifiers,
            proficient_skills,
            inventory,
            coins_gp,
        });
    }
    party
}

pub(in crate::narrative) struct TurnFactsContext<'a> {
    pub(in crate::narrative) constraints: &'a SessionZeroConstraints,
    pub(in crate::narrative) party: &'a [PartyHeroSnapshot],
    pub(in crate::narrative) transcript: &'a [SavedLine],
    pub(in crate::narrative) action: &'a IncomingAction,
    pub(in crate::narrative) actor_name: &'a str,
    pub(in crate::narrative) atlas_context: &'a str,
    pub(in crate::narrative) current_room: Value,
}

#[cfg(test)]
pub(in crate::narrative) fn build_turn_facts(
    state: &DmLoopState,
    context: TurnFactsContext<'_>,
) -> Value {
    build_turn_facts_with_spine(state, context, None, "")
}

/// Builds Pass-1 Storyteller `facts` JSON in cache-friendly order (`ALPHA-156`): slow-changing
/// `session_zero` and hidden `campaign_spine_dm_only` sit first for high Responses prompt-cache
/// hit rates, followed by `world_time`, `current_place`, bounded `character_ledger`,
/// `relevant_action_history`, `pacing`, top-12 unresolved `active_leads`, `atlas_context`,
/// `current_room`, `party` (with hero deeds/promises/tags), `scene_npcs`, `recent_rolls`,
/// `recent_transcript`, and `incoming_action`.
pub(in crate::narrative) fn build_turn_facts_with_spine(
    state: &DmLoopState,
    context: TurnFactsContext<'_>,
    spine: Option<&StorySpineState>,
    current_place_id: &str,
) -> Value {
    let TurnFactsContext {
        constraints,
        party,
        transcript,
        action,
        actor_name,
        atlas_context,
        current_room,
    } = context;
    let start = transcript.len().saturating_sub(MAXIMUM_TRANSCRIPT_TURNS);
    let recent: Vec<Value> = transcript[start..]
        .iter()
        .map(|line| {
            json!({
                "speaker": line.speaker.as_deref().unwrap_or(DEFAULT_SPEAKER),
                "text": line.text,
            })
        })
        .collect();
    let party_json: Vec<Value> = party
        .iter()
        .map(|hero| {
            let magic = hero.magic.as_ref();
            let ledger = spine.and_then(|s| s.characters.heroes.get(&hero.seat));
            let deeds: Vec<&str> = ledger
                .map(|entry| {
                    let take_start = entry
                        .notable_deeds
                        .len()
                        .saturating_sub(MAXIMUM_PROMPT_HERO_DEEDS);
                    entry.notable_deeds[take_start..]
                        .iter()
                        .map(String::as_str)
                        .collect()
                })
                .unwrap_or_default();
            let promises: &[String] =
                ledger.map_or(&[], |entry| entry.promises_or_debts.as_slice());
            let rep_tags: &[String] = ledger.map_or(&[], |entry| entry.reputation_tags.as_slice());
            json!({
                "seat": hero.seat,
                "name": hero.name,
                "species": hero.species,
                "class": hero.class,
                "level": hero.level,
                "hp": magic.map(|m| m.current_hp).or(hero.hp),
                "max_hp": magic.map(|m| m.max_hp).or(hero.max_hp),
                "temp_hp": magic.map(|m| m.temp_hp),
                "hit_dice_left": magic.map(|m| m.hit_dice_left),
                "hit_dice_max": magic.map(|m| m.hit_dice_max),
                "armor_class": hero.armor_class,
                "ability_modifiers": hero.ability_modifiers,
                "proficient_skills": hero.proficient_skills,
                "inventory": hero.inventory,
                "coins_gp": hero.coins_gp,
                "presentation": hero.presentation,
                "pronouns": hero.effective_pronouns(),
                "backstory": hero.backstory,
                "visual_condition": state.hero_visual_conditions.get(&hero.seat),
                "notable_deeds": deeds,
                "promises_or_debts": promises,
                "reputation_tags": rep_tags,
                "spell_slots": magic.map_or(&[][..], |m| m.spell_slots.as_slice()),
                "features": magic.map_or(&[][..], |m| m.features.as_slice()),
                "spellcasting_ability": magic.and_then(|m| m.spellcasting_ability.as_deref()),
                "spellcasting_mod": magic.and_then(|m| m.spellcasting_mod),
                "spell_save_dc": magic.and_then(|m| m.spell_save_dc),
                "spell_attack_bonus": magic.and_then(|m| m.spell_attack_bonus),
                "cantrips": magic.map_or(&[][..], |m| m.cantrips.as_slice()),
                "prepared_spells": magic.map_or(&[][..], |m| m.prepared_spells.as_slice()),
            })
        })
        .collect();
    let scene_npcs_json: Vec<Value> = state
        .scene_npcs
        .iter()
        .map(|npc| {
            let condition = Speech::npc_voice_slug(&npc.name)
                .and_then(|slug| state.npc_visual_conditions.get(&slug));
            json!({
                "name": npc.name,
                "look": npc.look,
                "voice_gender": npc.voice_gender.key(),
                "voice_age": npc.voice_age.key(),
                "visual_condition": condition,
            })
        })
        .collect();
    let present_npc_names: Vec<String> = state
        .scene_npcs
        .iter()
        .map(|npc| npc.name.clone())
        .collect();
    let lead_start = state
        .story_leads
        .len()
        .saturating_sub(MAXIMUM_PROMPT_ACTIVE_LEADS);
    let active_leads = &state.story_leads[lead_start..];

    let mut root = serde_json::Map::new();
    root.insert(
        "session_zero".to_owned(),
        json!({
            "humour": constraints.humour,
            "violence": constraints.violence,
            "novice_help": constraints.novice_help,
            "lines": constraints.lines,
            "veils": constraints.veils,
        }),
    );
    if let Some(spine_state) = spine {
        if spine_state.spine.is_seeded() {
            root.insert(
                "campaign_spine_dm_only".to_owned(),
                spine_state.spine.to_dm_only_json(),
            );
        }
        root.insert(
            "world_time".to_owned(),
            spine_state.world_clock.to_public_json(),
        );
        root.insert(
            "current_place".to_owned(),
            json!({
                "place_id": current_place_id,
                "place_name": state.current_location,
            }),
        );
        root.insert(
            "character_ledger".to_owned(),
            build_character_ledger_json(spine_state, current_place_id, &present_npc_names),
        );
        if !spine_state.location_plans.is_empty() || !spine_state.cast_schedule.is_empty() {
            root.insert(
                "town_roster_dm_only".to_owned(),
                spine_state.build_town_roster_dm_only_json(),
            );
        }
        root.insert(
            "relevant_action_history".to_owned(),
            json!(build_action_history_lines(
                spine_state,
                current_place_id,
                &present_npc_names
            )),
        );
        root.insert(
            "pacing".to_owned(),
            spine_state.pacing.to_turn_json(state.turn_number),
        );
    }
    root.insert(
        "adventure".to_owned(),
        json!({
            "title": state.adventure_title,
            "mode": state.adventure_mode.key(),
            "location": state.current_location,
            "turn_number": state.turn_number,
            "last_camera_shot": state.last_camera_shot.map(CameraShot::key),
            "active_leads": active_leads,
        }),
    );
    root.insert("atlas_context".to_owned(), json!(atlas_context));
    root.insert("current_room".to_owned(), current_room);
    root.insert("party".to_owned(), json!(party_json));
    root.insert("scene_npcs".to_owned(), json!(scene_npcs_json));
    root.insert("recent_rolls".to_owned(), json!(state.recent_rolls));
    let recent_narration: Vec<&str> = transcript
        .iter()
        .filter(|line| {
            line.speaker
                .as_deref()
                .is_none_or(|speaker| speaker.eq_ignore_ascii_case(DEFAULT_SPEAKER))
                && !line.text.trim().is_empty()
        })
        .rev()
        .take(3)
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    root.insert("recent_narration".to_owned(), json!(recent_narration));
    root.insert("recent_transcript".to_owned(), json!(recent));
    let admin_directive = parse_admin_directive(&action.text);
    let is_conversational_kind = matches!(action.kind, "talk" | "answer");
    let sole_scene_npc_target = (admin_directive.is_none()
        && is_conversational_kind
        && action
            .target
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        && state.scene_npcs.len() == 1)
        .then(|| state.scene_npcs[0].name.as_str());
    let pacing_directive = spine
        .map(|s| s.pacing.directive(state.turn_number))
        .unwrap_or(PacingDirective::Normal);
    let direct_dialogue_fast_path = admin_directive.is_none()
        && is_conversational_kind
        && !matches!(
            pacing_directive,
            PacingDirective::InjectWorldMove | PacingDirective::ResolveObstacleNow
        )
        && (sole_scene_npc_target.is_some()
            || action.target.as_deref().is_some_and(|target| {
                let trimmed = target.trim();
                !trimmed.is_empty()
                    && state.scene_npcs.iter().any(|npc| {
                        npc.name.eq_ignore_ascii_case(trimmed)
                            || crate::narrative::storybook_stage::npc_actor_key(&npc.name)
                                .trim_start_matches("npc-")
                                .replace('-', "_")
                                .eq_ignore_ascii_case(trimmed)
                    })
            }));
    let present_npc_names: Vec<&str> = state
        .scene_npcs
        .iter()
        .map(|npc| npc.name.as_str())
        .collect();
    let ambiguous_group_address = admin_directive.is_none()
        && action
            .target
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        && state.scene_npcs.len() >= 2;
    let effective_action_target = action.target.as_deref().or(sole_scene_npc_target);
    root.insert(
        "incoming_action".to_owned(),
        json!({
            "seat": action.seat,
            "actor_name": actor_name,
            "kind": action.kind,
            "text": action.text,
            "target": effective_action_target,
            "travel_place_id": action.travel_place_id,
            "is_admin_override": admin_directive.is_some(),
            "admin_directive": admin_directive,
            "direct_dialogue_fast_path": direct_dialogue_fast_path,
            "ambiguous_group_address": ambiguous_group_address,
            "present_npc_names": present_npc_names,
        }),
    );
    let mut facts = Value::Object(root);
    let current_world_min = spine.map(|s| s.world_clock.total_minutes());
    attach_timed_spell_facts(&mut facts, &state.active_timed_spells, current_world_min);
    attach_previous_suggested_labels(&mut facts, &state.adventure_title, current_place_id);
    facts
}
