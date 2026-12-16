//! Lossless Turn-0 world seeding from a [`ForgedWorldBlueprint`] into [`StoryRuntimeState`] and
//! [`InMemoryFactGraph`].

use df_knowledge::memory::{
    Attitude, BeliefConfidence, BeliefSource, EmotionalState, EmotionalTone, EntityCard,
    EntityKind, EntityStatus, FactKind, FactVisibility, InMemoryFactGraph, NewFact, NpcBelief,
    WorldHistoryEntry, normalize_entity_id,
};

use crate::story_blueprint::PlotSteeringState;

use super::super::clock::WorldClock;
use super::super::world_charter::{
    Faction, FactionRelationKind, ForgedWorldBlueprint, Front, NarrativeClock, WorldCharter,
};
use super::{StoryRuntimeState, assert_fact_safe};

impl StoryRuntimeState {
    /// Performs a 100% lossless Turn-0 commit of every charter rule, history era, faction, Front,
    /// clock, cast card, secret, and bond into `graph` and initializes runtime state.
    #[must_use]
    pub fn from_forged_world(
        blueprint: ForgedWorldBlueprint,
        opening_place_id: String,
        graph: &mut InMemoryFactGraph,
        turn_seq: u64,
    ) -> Self {
        let world_clock = WorldClock::new(
            1,
            blueprint.charter.starting_hour,
            blueprint.charter.starting_minute,
            blueprint.charter.starting_weather.clone(),
        );
        let start_min = world_clock.total_minutes();
        let region_subject = region_subject_id(&blueprint.charter.region_name, &opening_place_id);

        commit_cast_and_opening_place(&blueprint, &opening_place_id, graph);
        commit_charter_lore(
            &blueprint.charter,
            &region_subject,
            &opening_place_id,
            start_min,
            turn_seq,
            graph,
        );
        commit_history_eras(&blueprint.charter.history, start_min, turn_seq, graph);
        commit_factions(&blueprint.factions, start_min, turn_seq, graph);
        commit_fronts(&blueprint.fronts, start_min, turn_seq, graph);
        commit_clocks(&blueprint.clocks, graph);
        commit_secrets(&blueprint, start_min, turn_seq, graph);
        commit_bonds(&blueprint, start_min, turn_seq, graph);

        let closing_questions = if blueprint.closing_questions.is_empty() {
            blueprint
                .charter
                .genre
                .default_closing_questions()
                .iter()
                .map(|question| (*question).to_owned())
                .collect()
        } else {
            blueprint.closing_questions
        };

        Self {
            charter: blueprint.charter,
            factions: blueprint.factions,
            fronts: blueprint.fronts,
            clocks: blueprint.clocks,
            world_clock,
            npc_schedules: blueprint.schedules,
            encounters: blueprint.encounters,
            surprises: blueprint.surprises,
            steering: PlotSteeringState::default(),
            closing_questions,
            arc_number: 1,
            archived_arcs: Vec::new(),
            current_turn: 0,
            current_place_id: opening_place_id,
            turns_in_place: 0,
            turns_since_progress: 0,
            epilogue_ready: false,
        }
    }
}

fn commit_cast_and_opening_place(
    blueprint: &ForgedWorldBlueprint,
    opening_place_id: &str,
    graph: &mut InMemoryFactGraph,
) {
    let default_emotion = EmotionalState::default();
    for card in &blueprint.cast {
        let mut committed = card.clone();
        if let Some(profile) = &committed.backstory_profile
            && committed.emotional_state == default_emotion
            && profile.baseline_mood != EmotionalTone::Calm
        {
            committed.emotional_state = EmotionalState::from_baseline(profile.baseline_mood);
        }
        graph.upsert_entity(committed);
    }
    for place_id in &blueprint.place_ids {
        let trimmed = place_id.trim();
        if !trimmed.is_empty() && graph.entity(trimmed).is_none() {
            graph.upsert_entity(minimal_entity_card(trimmed, EntityKind::Place, trimmed));
        }
    }
    let trimmed_opening = opening_place_id.trim();
    if !trimmed_opening.is_empty() && graph.entity(trimmed_opening).is_none() {
        graph.upsert_entity(minimal_entity_card(
            trimmed_opening,
            EntityKind::Place,
            trimmed_opening,
        ));
    }
}

fn commit_charter_lore(
    charter: &WorldCharter,
    region_subject: &str,
    opening_place_id: &str,
    start_min: u64,
    turn_seq: u64,
    graph: &mut InMemoryFactGraph,
) {
    let place_opt = if opening_place_id.trim().is_empty() {
        None
    } else {
        Some(opening_place_id.to_owned())
    };
    if !charter.unmistakable_wonder.trim().is_empty() {
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!(
                    "{}: {}",
                    charter.region_name.trim(),
                    charter.unmistakable_wonder.trim()
                ),
                subject_id: region_subject.to_owned(),
                related_ids: Vec::new(),
                place_id: place_opt.clone(),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 5,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }
    if !charter.active_tension.trim().is_empty() {
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!("Active regional tension: {}", charter.active_tension.trim()),
                subject_id: region_subject.to_owned(),
                related_ids: Vec::new(),
                place_id: place_opt.clone(),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 4,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }
    for consequence in &charter.mundane_consequences {
        if !consequence.trim().is_empty() {
            assert_fact_safe(
                graph,
                NewFact {
                    id: None,
                    kind: FactKind::Lore,
                    text: consequence.trim().to_owned(),
                    subject_id: region_subject.to_owned(),
                    related_ids: Vec::new(),
                    place_id: place_opt.clone(),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Public,
                    salience: 3,
                    valid_from_world_min: start_min,
                    created_turn: 0,
                    source_turn_seq: turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                },
            );
        }
    }
    for norm in &charter.cultural_norms {
        if !norm.trim().is_empty() {
            assert_fact_safe(
                graph,
                NewFact {
                    id: None,
                    kind: FactKind::Lore,
                    text: norm.trim().to_owned(),
                    subject_id: region_subject.to_owned(),
                    related_ids: Vec::new(),
                    place_id: place_opt.clone(),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Public,
                    salience: 3,
                    valid_from_world_min: start_min,
                    created_turn: 0,
                    source_turn_seq: turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                },
            );
        }
    }
    for rule in &charter.world_rules {
        if !rule.trim().is_empty() {
            assert_fact_safe(
                graph,
                NewFact {
                    id: None,
                    kind: FactKind::Lore,
                    text: rule.trim().to_owned(),
                    subject_id: region_subject.to_owned(),
                    related_ids: Vec::new(),
                    place_id: place_opt.clone(),
                    witness_ids: Vec::new(),
                    visibility: FactVisibility::Public,
                    salience: 5,
                    valid_from_world_min: start_min,
                    created_turn: 0,
                    source_turn_seq: turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                },
            );
        }
    }
}

fn commit_history_eras(
    history: &[WorldHistoryEntry],
    start_min: u64,
    turn_seq: u64,
    graph: &mut InMemoryFactGraph,
) {
    for entry in history {
        graph.record_history(entry.clone());
        let mut card = minimal_entity_card(&entry.id, EntityKind::HistoryEra, &entry.title);
        card.summary = entry.summary.clone();
        card.location_id = entry.affected_place_ids.first().cloned();
        graph.upsert_entity(card);

        let mut related_ids = entry.affected_place_ids.clone();
        related_ids.extend(entry.affected_faction_ids.iter().cloned());
        let lingering = if entry.lingering_effects.is_empty() {
            String::new()
        } else {
            format!(" Lingering: {}", entry.lingering_effects.join("; "))
        };
        let text = format!(
            "[{}] {}: {}{}",
            entry.era.trim(),
            entry.title.trim(),
            entry.summary.trim(),
            lingering
        );
        assert_fact_safe(
            graph,
            NewFact {
                id: Some(format!("fact:{}", entry.id)),
                kind: FactKind::History,
                text,
                subject_id: entry.id.clone(),
                related_ids,
                place_id: entry.affected_place_ids.first().cloned(),
                witness_ids: Vec::new(),
                visibility: entry.visibility.clone(),
                salience: entry.salience.clamp(1, 5),
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }
}

fn commit_factions(
    factions: &[Faction],
    start_min: u64,
    turn_seq: u64,
    graph: &mut InMemoryFactGraph,
) {
    for faction in factions {
        let mut card = minimal_entity_card(&faction.id, EntityKind::Faction, &faction.name);
        card.location_id = faction.home_place_id.clone();
        card.summary = format!(
            "Desire: {}; Method: {}; Leverage: {}",
            faction.desire, faction.method, faction.leverage
        );
        if !faction.aesthetic_tell.trim().is_empty() {
            card.look = Some(faction.aesthetic_tell.clone());
        }
        graph.upsert_entity(card);

        let tell = if faction.aesthetic_tell.trim().is_empty() {
            String::new()
        } else {
            format!(" Tell: {}.", faction.aesthetic_tell.trim())
        };
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Lore,
                text: format!(
                    "Faction {} desires {}. Method: {}. Leverage: {}.{}",
                    faction.name.trim(),
                    faction.desire.trim(),
                    faction.method.trim(),
                    faction.leverage.trim(),
                    tell
                ),
                subject_id: faction.id.clone(),
                related_ids: Vec::new(),
                place_id: faction.home_place_id.clone(),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 4,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );

        for relation in &faction.relations {
            let visibility = if relation.kind == FactionRelationKind::SecretlyInfiltrated {
                FactVisibility::DmOnly
            } else {
                FactVisibility::Public
            };
            let note = if relation.note.trim().is_empty() {
                String::new()
            } else {
                format!(" ({})", relation.note.trim())
            };
            assert_fact_safe(
                graph,
                NewFact {
                    id: None,
                    kind: FactKind::Relationship,
                    text: format!(
                        "Faction {} is {} with {}{}.",
                        faction.name.trim(),
                        relation.kind.key(),
                        relation.target_faction_id.trim(),
                        note
                    ),
                    subject_id: faction.id.clone(),
                    related_ids: vec![relation.target_faction_id.clone()],
                    place_id: faction.home_place_id.clone(),
                    witness_ids: Vec::new(),
                    visibility,
                    salience: 4,
                    valid_from_world_min: start_min,
                    created_turn: 0,
                    source_turn_seq: turn_seq,
                    reveal_conditions: None,
                    embedding: None,
                },
            );
        }
    }
}

fn commit_fronts(fronts: &[Front], start_min: u64, turn_seq: u64, graph: &mut InMemoryFactGraph) {
    for front in fronts {
        let mut card = minimal_entity_card(&front.id, EntityKind::Front, &front.name);
        card.status = if front.active {
            EntityStatus::Active
        } else {
            EntityStatus::Resolved
        };
        card.faction_id = Some(front.faction_id.clone());
        card.summary = front.impending_doom.clone();
        graph.upsert_entity(card);

        assert_fact_safe(
            graph,
            NewFact {
                id: Some(format!("fact:{}", front.id)),
                kind: FactKind::Lore,
                text: format!(
                    "Front '{}' driven by {}: impending doom is {}",
                    front.name.trim(),
                    front.faction_id.trim(),
                    front.impending_doom.trim()
                ),
                subject_id: front.id.clone(),
                related_ids: vec![front.faction_id.clone()],
                place_id: front.portents.first().and_then(|p| p.place_id.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::DmOnly,
                salience: 5,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }
}

fn commit_clocks(clocks: &[NarrativeClock], graph: &mut InMemoryFactGraph) {
    for clock in clocks {
        let mut card = minimal_entity_card(&clock.id, EntityKind::Clock, &clock.name);
        card.status = if clock.completed {
            EntityStatus::Resolved
        } else {
            EntityStatus::Active
        };
        card.location_id = clock.place_id.clone();
        card.summary = clock.on_fill_consequence.clone();
        graph.upsert_entity(card);
    }
}

fn commit_secrets(
    blueprint: &ForgedWorldBlueprint,
    start_min: u64,
    turn_seq: u64,
    graph: &mut InMemoryFactGraph,
) {
    for secret in &blueprint.secrets {
        let visibility = if secret.known_by.is_empty() {
            FactVisibility::DmOnly
        } else {
            FactVisibility::PrivateTo(secret.known_by.clone())
        };
        assert_fact_safe(
            graph,
            NewFact {
                id: Some(secret.id.clone()),
                kind: FactKind::Secret,
                text: secret.text.clone(),
                subject_id: secret.subject_id.clone(),
                related_ids: secret.known_by.clone(),
                place_id: secret.place_id.clone(),
                witness_ids: secret.known_by.clone(),
                visibility,
                salience: secret.salience.clamp(1, 5),
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: Some(secret.reveal_conditions.clone()),
                embedding: None,
            },
        );
        for holder_id in &secret.known_by {
            graph.add_belief(NpcBelief {
                id: format!("belief:{}:{}", secret.id, normalize_entity_id(holder_id)),
                holder_id: holder_id.clone(),
                claim: secret.text.clone(),
                about_ids: vec![secret.subject_id.clone()],
                source: BeliefSource::OwnSecret,
                confidence: BeliefConfidence::Certain,
                active: true,
                created_turn: 0,
                source_turn_seq: turn_seq,
            });
        }
    }
}

fn commit_bonds(
    blueprint: &ForgedWorldBlueprint,
    start_min: u64,
    turn_seq: u64,
    graph: &mut InMemoryFactGraph,
) {
    for bond in &blueprint.bonds {
        let visibility = if bond.public {
            FactVisibility::Public
        } else {
            FactVisibility::PrivateTo(vec![bond.from.clone(), bond.to.clone()])
        };
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Relationship,
                text: format!(
                    "{} ({}) {}: {}",
                    bond.from.trim(),
                    bond.kind.trim(),
                    bond.to.trim(),
                    bond.history.trim()
                ),
                subject_id: bond.from.clone(),
                related_ids: vec![bond.to.clone()],
                place_id: None,
                witness_ids: vec![bond.from.clone(), bond.to.clone()],
                visibility,
                salience: 4,
                valid_from_world_min: start_min,
                created_turn: 0,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }
}

fn minimal_entity_card(id: &str, kind: EntityKind, display_name: &str) -> EntityCard {
    EntityCard {
        id: id.to_owned(),
        kind,
        display_name: display_name.to_owned(),
        aliases: Vec::new(),
        status: EntityStatus::Active,
        location_id: None,
        faction_id: None,
        summary: String::new(),
        look: None,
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
    }
}

fn region_subject_id(region_name: &str, opening_place_id: &str) -> String {
    let trimmed = region_name.trim();
    if !trimmed.is_empty() {
        let mut slug = String::from("region:");
        let mut last_sep = false;
        for ch in trimmed.chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                last_sep = false;
            } else if !last_sep {
                slug.push('_');
                last_sep = true;
            }
        }
        let cleaned = slug.trim_end_matches('_');
        if cleaned != "region:" {
            return cleaned.to_owned();
        }
    }
    if !opening_place_id.trim().is_empty() {
        opening_place_id.trim().to_owned()
    } else {
        "region:world".to_owned()
    }
}
