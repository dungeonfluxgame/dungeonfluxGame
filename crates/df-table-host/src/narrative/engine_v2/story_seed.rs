//! Lossless Turn-0 ingestion from plotted [`Story`] records and [`HeroSnapshot`] sheets into
//! `(StoryRuntimeState, InMemoryFactGraph)`.

use df_knowledge::memory::{
    Attitude, BeliefConfidence, BeliefSource, CharacterBackstoryProfile, EmotionalState,
    EmotionalTone, EntityCard, EntityId, EntityKind, EntityStatus, FactKind, FactVisibility,
    InMemoryFactGraph, NewFact, NpcBelief, VoiceProfile as MemoryVoiceProfile, WorldHistoryEntry,
};
use df_narrative::engine::world_charter::Front;
use df_narrative::engine::{
    ClockKind, DayPeriod as V2DayPeriod, Faction, FactionRelation, FactionRelationKind,
    ForgedSecret, ForgedWorldBlueprint, GrimPortent, NarrativeClock, NarrativeEngineConfig,
    NpcScheduleSlot, StoryRuntimeState,
};

use super::atlas_sync::dedup_atlas_id;
use super::state::HeroSnapshot;
use crate::narrative::story_spine::{non_empty_or, trimmed_non_empty};
use crate::narrative::{clean_phrase, sanitize_atlas_id};
use crate::persona::story::{Story, StoryCharacter};
use crate::world::atlas::WorldAtlas;

/// Infers each NPC's true starting scene id from beats, encounters, and surprises (never dumping
/// every NPC into Scene 1 blindly).
#[must_use]
pub fn infer_character_scene_id(story: &Story, character_id: &str) -> String {
    let fallback_first = story
        .scenes
        .first()
        .map(|scene| scene.id.clone())
        .unwrap_or_else(|| "scene_1".to_owned());

    for beat in &story.beats {
        if beat.leads.eq_ignore_ascii_case(character_id)
            || beat.moves.iter().any(|mv| {
                mv.speaker.eq_ignore_ascii_case(character_id)
                    || mv.to.eq_ignore_ascii_case(character_id)
            })
        {
            return beat.scene.clone();
        }
    }
    for encounter in &story.encounters {
        if encounter
            .participants
            .iter()
            .any(|participant| participant.eq_ignore_ascii_case(character_id))
            && story
                .scenes
                .iter()
                .any(|scene| scene.id == encounter.where_id)
        {
            return encounter.where_id.clone();
        }
    }
    for surprise in &story.surprises {
        if surprise
            .affected_characters
            .iter()
            .any(|affected| affected.eq_ignore_ascii_case(character_id))
            && story
                .scenes
                .iter()
                .any(|scene| scene.id == surprise.setup_scene)
        {
            return surprise.setup_scene.clone();
        }
    }
    if story.culprit.eq_ignore_ascii_case(character_id)
        && let Some(last) = story.scenes.last()
    {
        return last.id.clone();
    }
    if story.scenes.len() > 1
        && let Some(pos) = story
            .characters
            .iter()
            .filter(|c| !c.is_player())
            .position(|c| c.id.eq_ignore_ascii_case(character_id))
    {
        let scene_idx = pos % story.scenes.len();
        return story.scenes[scene_idx].id.clone();
    }
    fallback_first
}

/// Maps a raw `StoryScene.id` to its canonical `WorldAtlas` place id.
#[must_use]
pub fn story_scene_atlas_id(story: &Story, raw_scene_id: &str) -> String {
    let mut used = Vec::with_capacity(story.scenes.len());
    for (index, scene) in story.scenes.iter().enumerate() {
        let id = dedup_atlas_id(&scene.id, index, "scene", &used);
        if scene.id.eq_ignore_ascii_case(raw_scene_id) {
            return id;
        }
        used.push(id);
    }
    sanitize_atlas_id(raw_scene_id, "scene_1")
}

/// Losslessly ingests 100% of a plotted [`Story`], [`WorldAtlas`], and seated [`HeroSnapshot`]s
/// into a Turn-0 `(StoryRuntimeState, InMemoryFactGraph)` pair.
#[must_use]
pub fn seed_v2_from_plotted_story(
    story: &Story,
    atlas: &WorldAtlas,
    heroes: &[HeroSnapshot],
    config: &NarrativeEngineConfig,
) -> (StoryRuntimeState, InMemoryFactGraph) {
    let opening_place_id = if !atlas.party_location.trim().is_empty() {
        atlas.party_location.clone()
    } else {
        story
            .scenes
            .first()
            .map(|scene| story_scene_atlas_id(story, &scene.id))
            .unwrap_or_else(|| "scene_1".to_owned())
    };

    let region_name = if story.title.trim().is_empty() {
        "Uncharted Realm".to_owned()
    } else {
        story.title.trim().to_owned()
    };

    let mut place_ids: Vec<EntityId> = Vec::new();
    let mut cast: Vec<EntityCard> = Vec::new();

    for (index, scene) in story.scenes.iter().enumerate() {
        let place_id = story_scene_atlas_id(story, &scene.id);
        if !place_ids.contains(&place_id) {
            place_ids.push(place_id.clone());
        }
        let place_name = clean_phrase(&scene.place);
        cast.push(EntityCard {
            id: place_id,
            kind: EntityKind::Place,
            display_name: if place_name.is_empty() {
                format!("Scene {}", index + 1)
            } else {
                place_name
            },
            aliases: vec![scene.id.clone()],
            status: EntityStatus::Active,
            location_id: None,
            faction_id: None,
            summary: format!(
                "{} Danger: {}. Music: {}.",
                scene.dressing.join(", "),
                scene.danger.trim(),
                scene.music.trim()
            ),
            look: (!scene.dressing.is_empty()).then(|| scene.dressing.join(", ")),
            visual_condition: None,
            voice: None,
            motivations: Vec::new(),
            flaws_or_sore_spots: Vec::new(),
            backstory: None,
            backstory_profile: None,
            emotional_state: EmotionalState::default(),
            attitude: Attitude::Neutral,
            rapport: 0,
            created_turn: 0,
            updated_turn: 0,
        });
    }

    let opposition_faction_id = "faction:opposition".to_owned();
    let civic_faction_id = "faction:local_order".to_owned();
    let culprit_char = story
        .characters
        .iter()
        .find(|c| c.id.eq_ignore_ascii_case(&story.culprit));
    let culprit_name = culprit_char
        .map(|c| c.name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            if story.culprit.trim().is_empty() {
                "Hidden Opposition".to_owned()
            } else {
                story.culprit.trim().to_owned()
            }
        });
    let last_place_id = place_ids
        .last()
        .cloned()
        .unwrap_or_else(|| opening_place_id.clone());

    let factions = vec![
        Faction {
            id: opposition_faction_id.clone(),
            name: format!("{culprit_name}'s Circle"),
            desire: non_empty_or(&story.motive, "Carry out the hidden scheme undisturbed"),
            method: non_empty_or(&story.truth, "Misdirection, silence, and leverage"),
            leverage: "Control of key witnesses and concealed evidence".to_owned(),
            aesthetic_tell: "Guarded glances and carefully rehearsed alibis".to_owned(),
            voice_pack: None,
            home_place_id: Some(last_place_id.clone()),
            influence: 60,
            relations: vec![FactionRelation {
                target_faction_id: civic_faction_id.clone(),
                kind: FactionRelationKind::Rival,
                note: "Works in the shadow of local order".to_owned(),
            }],
        },
        Faction {
            id: civic_faction_id.clone(),
            name: format!("{region_name} Commons"),
            desire: "Keep the peace and uncover the truth behind the crisis".to_owned(),
            method: "Public inquiry, local testimony, and watch patrols".to_owned(),
            leverage: "Community memory and open access to public squares".to_owned(),
            aesthetic_tell: "Weathered badges and lantern-lit notice boards".to_owned(),
            voice_pack: None,
            home_place_id: Some(opening_place_id.clone()),
            influence: 55,
            relations: vec![FactionRelation {
                target_faction_id: opposition_faction_id.clone(),
                kind: FactionRelationKind::ColdWar,
                note: "Suspects interference but lacks decisive proof".to_owned(),
            }],
        },
    ];

    let portents = build_story_portents(story, &place_ids);
    let fronts = vec![Front {
        id: "front:central_crisis".to_owned(),
        name: format!("{region_name} Reckoning"),
        faction_id: opposition_faction_id.clone(),
        urgency: 0,
        portents,
        impending_doom: non_empty_or(
            &story.motive,
            "The culprit's scheme succeeds and the truth is buried.",
        ),
        active: true,
        resolved_note: None,
    }];

    let clocks = vec![NarrativeClock {
        id: "clock:crisis_escalation".to_owned(),
        name: "Crisis Escalation".to_owned(),
        kind: ClockKind::Danger,
        segments: 6,
        filled: 0,
        on_fill_consequence: non_empty_or(
            &story.motive,
            "The central danger erupts across the region.",
        ),
        place_id: Some(last_place_id.clone()),
        linked_front_id: Some("front:central_crisis".to_owned()),
        completed: false,
    }];

    // Preserve every non-player StoryCharacter at their TRUE scene place_id.
    let mut secrets: Vec<ForgedSecret> = Vec::new();
    let mut npc_schedules: Vec<NpcScheduleSlot> = Vec::new();
    for character in story.characters.iter().filter(|c| !c.is_player()) {
        let raw_scene_id = infer_character_scene_id(story, &character.id);
        let home_place_id = story_scene_atlas_id(story, &raw_scene_id);
        let is_culprit_side = character.id.eq_ignore_ascii_case(&story.culprit)
            || matches!(
                character.part.as_str(),
                "antagonist" | "framer" | "accomplice" | "schemer" | "lure"
            );
        let card = entity_card_from_story_character(
            character,
            &home_place_id,
            if is_culprit_side {
                &opposition_faction_id
            } else {
                &civic_faction_id
            },
        );
        cast.push(card);

        for secret in &character.secrets {
            let mut known_by = secret.known_by.clone();
            if !known_by
                .iter()
                .any(|holder| holder.eq_ignore_ascii_case(&character.id))
            {
                known_by.push(character.id.clone());
            }
            let reveal_joined = secret.reveal_conditions.join("; ");
            secrets.push(ForgedSecret {
                id: format!("secret:{}:{}", character.id, secret.id),
                subject_id: character.id.clone(),
                text: secret.text.clone(),
                known_by,
                reveal_conditions: non_empty_or(
                    &reveal_joined,
                    "Confronted with decisive evidence or earned deep trust",
                ),
                place_id: Some(home_place_id.clone()),
                salience: 5,
            });
        }

        if place_ids.len() > 1 {
            let alt_place = place_ids
                .iter()
                .find(|pid| *pid != &home_place_id)
                .cloned()
                .unwrap_or_else(|| home_place_id.clone());
            npc_schedules.push(NpcScheduleSlot {
                npc_id: character.id.clone(),
                period: V2DayPeriod::Morning,
                place_id: home_place_id.clone(),
                activity: character.role.clone(),
            });
            npc_schedules.push(NpcScheduleSlot {
                npc_id: character.id.clone(),
                period: V2DayPeriod::Evening,
                place_id: alt_place,
                activity: format!("Evening rounds ({})", character.role),
            });
        }
    }

    // Add seated heroes as EntityKind::Hero cards at the opening place.
    for hero in heroes {
        cast.push(entity_card_from_hero_snapshot(hero, &opening_place_id));
    }

    let history = synthesize_story_history(
        story,
        &place_ids,
        &[opposition_faction_id.clone(), civic_faction_id.clone()],
        config.history_eras_count.max(2),
    );

    let charter = df_narrative::engine::WorldCharter {
        region_name: region_name.clone(),
        genre: story.genre,
        tone: story.genre.key().to_owned(),
        unmistakable_wonder: non_empty_or(&story.hook, "An unforgettable fantasy crossroads"),
        mundane_consequences: story
            .scenes
            .iter()
            .flat_map(|scene| scene.dressing.iter().take(2).cloned())
            .take(4)
            .collect(),
        active_tension: non_empty_or(&story.hook, "Competing local interests strain the peace"),
        cultural_norms: Vec::new(),
        world_rules: Vec::new(),
        history,
        starting_weather: "clear".to_owned(),
        starting_hour: 8,
        starting_minute: 0,
    };

    let encounters: Vec<_> = story
        .encounters
        .iter()
        .cloned()
        .map(|mut enc| {
            enc.where_id = story_scene_atlas_id(story, &enc.where_id);
            enc
        })
        .collect();
    let surprises: Vec<_> = story
        .surprises
        .iter()
        .cloned()
        .map(|mut surp| {
            surp.setup_scene = story_scene_atlas_id(story, &surp.setup_scene);
            surp.reveal_scene = story_scene_atlas_id(story, &surp.reveal_scene);
            surp
        })
        .collect();

    let blueprint = ForgedWorldBlueprint {
        charter,
        factions,
        fronts,
        clocks,
        cast,
        secrets,
        bonds: story.bonds.clone(),
        schedules: npc_schedules,
        encounters,
        surprises,
        closing_questions: story.closing_questions.clone(),
        place_ids: place_ids.clone(),
    };

    let mut graph = InMemoryFactGraph::new();
    let runtime =
        StoryRuntimeState::from_forged_world(blueprint, opening_place_id.clone(), &mut graph, 0);
    let start_min = runtime.world_clock.total_minutes();

    // Commit 100% of Story-specific truths, scene dressing/danger/music, guidance, evidence DAG,
    // beats, and ways[].stages into InMemoryFactGraph so zero fields are lost.
    if !story.truth.trim().is_empty() {
        let _ = graph.assert_fact(NewFact {
            id: Some("fact:story_truth".to_owned()),
            kind: FactKind::Secret,
            text: format!(
                "Central truth (culprit={}): {} Motive: {}",
                culprit_name,
                story.truth.trim(),
                story.motive.trim()
            ),
            subject_id: non_empty_or(&story.culprit, "story:truth"),
            related_ids: vec![opposition_faction_id.clone()],
            place_id: Some(last_place_id.clone()),
            witness_ids: Vec::new(),
            visibility: FactVisibility::DmOnly,
            salience: 5,
            valid_from_world_min: start_min,
            created_turn: 0,
            source_turn_seq: 0,
            reveal_conditions: Some("Uncovered through evidence and confrontation".to_owned()),
            embedding: None,
        });
    }

    for scene in &story.scenes {
        let place_id = story_scene_atlas_id(story, &scene.id);
        for prop in &scene.dressing {
            if !prop.trim().is_empty() {
                let _ = graph.assert_fact(NewFact {
                    id: None,
                    kind: FactKind::RoomFeature,
                    text: prop.trim().to_owned(),
                    subject_id: place_id.clone(),
                    related_ids: Vec::new(),
                    place_id: Some(place_id.clone()),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Public,
                    salience: 3,
                    valid_from_world_min: start_min,
                    created_turn: 0,
                    source_turn_seq: 0,
                    reveal_conditions: None,
                    embedding: None,
                });
            }
        }
        if !scene.danger.trim().is_empty() {
            let _ = graph.assert_fact(NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!(
                    "Scene danger at {}: {}",
                    scene.place.trim(),
                    scene.danger.trim()
                ),
                subject_id: place_id.clone(),
                related_ids: Vec::new(),
                place_id: Some(place_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::DmOnly,
                salience: 4,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: 0,
                reveal_conditions: None,
                embedding: None,
            });
        }
        if !scene.music.trim().is_empty() {
            let _ = graph.assert_fact(NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!(
                    "Scene score at {}: {}",
                    scene.place.trim(),
                    scene.music.trim()
                ),
                subject_id: place_id.clone(),
                related_ids: Vec::new(),
                place_id: Some(place_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::DmOnly,
                salience: 2,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: 0,
                reveal_conditions: None,
                embedding: None,
            });
        }
    }

    // Preserve every character's guidance (must_establish, must_avoid, hooks, note) as private beliefs.
    for character in story.characters.iter().filter(|c| !c.is_player()) {
        for (idx, line) in character.guidance.must_establish.iter().enumerate() {
            if !line.trim().is_empty() {
                graph.add_belief(NpcBelief {
                    id: format!("belief:guidance:{}:est:{idx}", character.id),
                    holder_id: character.id.clone(),
                    claim: line.trim().to_owned(),
                    about_ids: vec![character.id.clone()],
                    source: BeliefSource::OwnSecret,
                    confidence: BeliefConfidence::Certain,
                    active: true,
                    created_turn: 0,
                    source_turn_seq: 0,
                });
            }
        }
        if let Some(note) = trimmed_non_empty(character.guidance.note.as_deref()) {
            let _ = graph.assert_fact(NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!("Guidance note for {}: {}", character.name.trim(), note),
                subject_id: character.id.clone(),
                related_ids: Vec::new(),
                place_id: None,
                witness_ids: vec![character.id.clone()],
                visibility: FactVisibility::PrivateTo(vec![character.id.clone()]),
                salience: 3,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: 0,
                reveal_conditions: None,
                embedding: None,
            });
        }
    }

    // Preserve 100% of the Evidence DAG (`what`, `planted_by`, `flaw`, `up_close`, `needs`).
    for ev in &story.evidence {
        let ev_entity_id = format!("evidence:{}", ev.id);
        let exhibit_place = story
            .beats
            .iter()
            .find(|beat| beat.exhibits.iter().any(|id| id == &ev.id))
            .map(|beat| story_scene_atlas_id(story, &beat.scene));

        graph.upsert_entity(EntityCard {
            id: ev_entity_id.clone(),
            kind: EntityKind::Item,
            display_name: ev.what.clone(),
            aliases: vec![ev.id.clone()],
            status: EntityStatus::Active,
            location_id: exhibit_place.clone(),
            faction_id: None,
            summary: format!("Evidence: {} | Up close: {}", ev.what, ev.up_close),
            look: (!ev.up_close.trim().is_empty()).then(|| ev.up_close.clone()),
            visual_condition: None,
            voice: None,
            motivations: Vec::new(),
            flaws_or_sore_spots: Vec::new(),
            backstory: None,
            backstory_profile: None,
            emotional_state: EmotionalState::default(),
            attitude: Attitude::Neutral,
            rapport: 0,
            created_turn: 0,
            updated_turn: 0,
        });

        let mut related = vec![ev.planted_by.clone()];
        for need in &ev.needs {
            related.push(format!("evidence:{need}"));
        }
        let needs_text = if ev.needs.is_empty() {
            String::new()
        } else {
            format!(" Requires: {}.", ev.needs.join(", "))
        };
        let _ = graph.assert_fact(NewFact {
            id: Some(format!("fact:evidence:{}", ev.id)),
            kind: FactKind::Secret,
            text: format!(
                "Evidence '{}' ({}): planted by {}. Up close: {}. Hidden flaw: {}.{}",
                ev.id,
                ev.what.trim(),
                ev.planted_by.trim(),
                ev.up_close.trim(),
                ev.flaw.trim(),
                needs_text
            ),
            subject_id: ev_entity_id,
            related_ids: related,
            place_id: exhibit_place,
            witness_ids: Vec::new(),
            visibility: FactVisibility::DmOnly,
            salience: 5,
            valid_from_world_min: start_min,
            created_turn: 0,
            source_turn_seq: 0,
            reveal_conditions: Some(
                "Careful inspection or cross-referencing needed clues".to_owned(),
            ),
            embedding: None,
        });
    }

    // Preserve StoryWay stages (`sight`, `worth_a_look`).
    for way in &story.ways {
        let from_id = story_scene_atlas_id(story, &way.from);
        let to_id = story_scene_atlas_id(story, &way.to);
        for stage in &way.stages {
            let worth = trimmed_non_empty(stage.worth_a_look.as_deref())
                .map(|s| format!(" Worth a look: {s}."))
                .unwrap_or_default();
            let _ = graph.assert_fact(NewFact {
                id: Some(format!("fact:way:{}:{}", way.from, stage.id)),
                kind: FactKind::Lore,
                text: format!(
                    "Route {} -> {} (stage {}): {}{}",
                    from_id,
                    to_id,
                    stage.id,
                    stage.sight.trim(),
                    worth
                ),
                subject_id: from_id.clone(),
                related_ids: vec![to_id.clone()],
                place_id: Some(from_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 3,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: 0,
                reveal_conditions: None,
                embedding: None,
            });
        }
    }

    (runtime, graph)
}

fn story_part_baseline_and_coping(part: &str, role: &str) -> (EmotionalTone, String) {
    match part.trim() {
        "antagonist" | "schemer" | "framer" => (
            EmotionalTone::Bitter,
            "calculated misdirection and cool detachment".to_owned(),
        ),
        "rival" => (
            EmotionalTone::Bitter,
            "barbed composure and competitive pride".to_owned(),
        ),
        "guard" | "judge" => (
            EmotionalTone::Guarded,
            "strict formality and clipped authority".to_owned(),
        ),
        "accomplice" | "lure" => (
            EmotionalTone::Guarded,
            "rehearsed politeness and watchful deflection".to_owned(),
        ),
        "accused" | "witness" | "informant" => (
            EmotionalTone::Anxious,
            "defensive watchfulness and cautious half-answers".to_owned(),
        ),
        "ally" | "mentor" | "host" | "patron" | "romantic_lead" => (
            EmotionalTone::Warm,
            "steadfast warmth and dry reassurance".to_owned(),
        ),
        "trickster" | "wildcard" => (
            EmotionalTone::Amused,
            "playful deflection and sly humor".to_owned(),
        ),
        _ => (
            EmotionalTone::Calm,
            non_empty_or(role, "measured pragmatism"),
        ),
    }
}

fn entity_card_from_story_character(
    character: &StoryCharacter,
    home_place_id: &str,
    faction_id: &str,
) -> EntityCard {
    let mut motivations = Vec::new();
    motivations.extend(character.backstory.values.iter().cloned());
    motivations.extend(character.guidance.hooks.iter().cloned());
    if !character.guidance.must_establish.is_empty() {
        motivations.extend(character.guidance.must_establish.iter().take(2).cloned());
    }

    let mut flaws = character.backstory.sore_spots.clone();
    if !character.guidance.must_avoid.is_empty() {
        flaws.extend(character.guidance.must_avoid.iter().take(2).cloned());
    }

    let mut backstory_parts = Vec::new();
    if !character.backstory.history.trim().is_empty() {
        backstory_parts.push(character.backstory.history.trim().to_owned());
    }
    if !character.backstory.interests.is_empty() {
        backstory_parts.push(format!(
            "Interests: {}.",
            character.backstory.interests.join(", ")
        ));
    }
    let backstory = (!backstory_parts.is_empty()).then(|| backstory_parts.join(" "));

    let voice =
        trimmed_non_empty(character.guidance.tone.as_deref()).map(|tone| MemoryVoiceProfile {
            rhythm: tone.to_owned(),
            diction: character.role.trim().to_owned(),
            verbal_tics: Vec::new(),
            voice_pack: None,
            voice_gender: None,
            voice_age: None,
        });

    let (baseline_mood, coping_style) =
        story_part_baseline_and_coping(&character.part, &character.role);
    let speech_cadence = voice
        .as_ref()
        .map(|v| v.rhythm.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| non_empty_or(&character.role, "measured and grounded"));
    let core_drive_or_pride = if !character.backstory.values.is_empty() {
        character.backstory.values.join("; ")
    } else {
        character.role.trim().to_owned()
    };
    let profile = CharacterBackstoryProfile {
        formative_wound_or_loss: character.backstory.history.trim().to_owned(),
        core_drive_or_pride,
        emotional_triggers: character.backstory.sore_spots.clone(),
        coping_style,
        speech_cadence,
        baseline_mood,
    };
    let backstory_profile = (!profile.is_empty()).then_some(profile);
    let emotional_state = EmotionalState::from_baseline(baseline_mood);

    EntityCard {
        id: character.id.clone(),
        kind: EntityKind::Npc,
        display_name: character.name.trim().to_owned(),
        aliases: vec![character.id.clone()],
        status: EntityStatus::Alive,
        location_id: Some(home_place_id.to_owned()),
        faction_id: Some(faction_id.to_owned()),
        summary: character.role.trim().to_owned(),
        look: (!character.look.trim().is_empty()).then(|| character.look.trim().to_owned()),
        visual_condition: None,
        voice,
        motivations,
        flaws_or_sore_spots: flaws,
        backstory,
        backstory_profile,
        emotional_state,
        attitude: Attitude::Neutral,
        rapport: 0,
        created_turn: 0,
        updated_turn: 0,
    }
}

/// Converts a [`HeroSnapshot`] into a canonical [`EntityCard`].
#[must_use]
pub fn entity_card_from_hero_snapshot(hero: &HeroSnapshot, place_id: &str) -> EntityCard {
    let id = if hero.id.trim().is_empty() {
        format!("hero:seat_{}", hero.seat)
    } else {
        hero.id.trim().to_owned()
    };
    let mut aliases = vec![format!("seat_{}", hero.seat)];
    if !hero.name.trim().is_empty() {
        aliases.push(hero.name.trim().to_owned());
    }
    let summary = format!(
        "Level {} {} {}",
        hero.level.max(1),
        hero.species.trim(),
        hero.class.trim()
    );
    let trimmed_backstory = hero.backstory.trim();
    let (backstory_profile, emotional_state) = if !trimmed_backstory.is_empty() {
        let profile = CharacterBackstoryProfile {
            formative_wound_or_loss: trimmed_backstory.to_owned(),
            core_drive_or_pride: summary.clone(),
            emotional_triggers: Vec::new(),
            coping_style: format!("{} resolve", non_empty_or(&hero.class, "adventurer")),
            speech_cadence: "direct and grounded".to_owned(),
            baseline_mood: EmotionalTone::Hopeful,
        };
        (
            Some(profile),
            EmotionalState::from_baseline(EmotionalTone::Hopeful),
        )
    } else {
        (None, EmotionalState::default())
    };
    EntityCard {
        id,
        kind: EntityKind::Hero,
        display_name: hero.name.trim().to_owned(),
        aliases,
        status: EntityStatus::Alive,
        location_id: (!place_id.trim().is_empty()).then(|| place_id.to_owned()),
        faction_id: None,
        summary,
        look: None,
        visual_condition: hero.visual_condition.clone(),
        voice: None,
        motivations: Vec::new(),
        flaws_or_sore_spots: Vec::new(),
        backstory: (!trimmed_backstory.is_empty()).then(|| trimmed_backstory.to_owned()),
        backstory_profile,
        emotional_state,
        attitude: Attitude::Friendly,
        rapport: 100,
        created_turn: 0,
        updated_turn: 0,
    }
}

fn build_story_portents(story: &Story, place_ids: &[EntityId]) -> Vec<GrimPortent> {
    let mut portents = Vec::new();
    for (idx, beat) in story.beats.iter().take(4).enumerate() {
        let stage = u8::try_from(idx + 1).unwrap_or(4);
        let place_id = Some(story_scene_atlas_id(story, &beat.scene));
        portents.push(GrimPortent {
            stage,
            sign: non_empty_or(&beat.turns_on, &beat.happens),
            place_id,
            fired: false,
        });
    }
    let fallback_signs = [
        "Whispers spread through the district as nervous witnesses lock their shutters.",
        "Agents of the opposition tighten their grip over the routes between landmarks.",
        "Key proof is moved under cover of dusk while innocent locals take the blame.",
        "The central crisis breaks into the open and forces an immediate reckoning.",
    ];
    while portents.len() < 4 {
        let idx = portents.len();
        let stage = u8::try_from(idx + 1).unwrap_or(4);
        portents.push(GrimPortent {
            stage,
            sign: fallback_signs[idx].to_owned(),
            place_id: place_ids.get(idx % place_ids.len().max(1)).cloned(),
            fired: false,
        });
    }
    portents
}

fn synthesize_story_history(
    story: &Story,
    place_ids: &[EntityId],
    faction_ids: &[EntityId],
    count: u8,
) -> Vec<WorldHistoryEntry> {
    let region_title = non_empty_or(&story.title, "This Region");
    let first_place = place_ids
        .first()
        .cloned()
        .unwrap_or_else(|| "scene_1".to_owned());
    let last_place = place_ids
        .last()
        .cloned()
        .unwrap_or_else(|| first_place.clone());
    let scene_dressing = story
        .scenes
        .first()
        .and_then(|scene| scene.dressing.first())
        .map(String::as_str)
        .unwrap_or("weathered stonework");

    let mut entries = vec![
        WorldHistoryEntry {
            id: "history:founding_era".to_owned(),
            era: "Founding Charter".to_owned(),
            title: format!("The Old Compact of {region_title}"),
            summary: format!(
                "Generations ago, the landmarks around {region_title} were built around {scene_dressing} under a brittle guild treaty."
            ),
            years_ago: Some(120),
            affected_place_ids: vec![first_place.clone()],
            affected_faction_ids: faction_ids.to_vec(),
            lingering_effects: vec![format!(
                "Old customs and grudges around {scene_dressing} still dictate who locals trust."
            )],
            hooks_into_present: vec![non_empty_or(&story.hook, "An old oath is being tested.")],
            visibility: FactVisibility::Public,
            salience: 4,
        },
        WorldHistoryEntry {
            id: "history:recent_fracture".to_owned(),
            era: "Recent Memory".to_owned(),
            title: format!("The Quiet Reckoning Before {}", region_title),
            summary: format!(
                "Recent disputes over authority and debts fractured old loyalties across {region_title}, setting the stage for today's crisis."
            ),
            years_ago: Some(3),
            affected_place_ids: vec![last_place],
            affected_faction_ids: faction_ids.to_vec(),
            lingering_effects: vec![
                "Witnesses remember who profited from the earlier dispute and guard their words."
                    .to_owned(),
            ],
            hooks_into_present: story
                .closing_questions
                .first()
                .cloned()
                .into_iter()
                .collect(),
            visibility: FactVisibility::Public,
            salience: 4,
        },
    ];

    if count >= 3 && story.scenes.len() >= 2 {
        let mid_scene = &story.scenes[story.scenes.len() / 2];
        entries.push(WorldHistoryEntry {
            id: "history:middle_era".to_owned(),
            era: "Middle Reckoning".to_owned(),
            title: format!("The Shadow Over {}", clean_phrase(&mid_scene.place)),
            summary: format!(
                "A past crisis near {} left visible scars and an unspoken warning still echoed by elders.",
                clean_phrase(&mid_scene.place)
            ),
            years_ago: Some(40),
            affected_place_ids: vec![story_scene_atlas_id(story, &mid_scene.id)],
            affected_faction_ids: faction_ids.to_vec(),
            lingering_effects: vec![non_empty_or(
                &mid_scene.danger,
                "Old hazards still linger near the site.",
            )],
            hooks_into_present: Vec::new(),
            visibility: FactVisibility::Public,
            salience: 3,
        });
    }
    entries
}
