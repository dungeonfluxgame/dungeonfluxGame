//! Sequel arc archival handoff and public/DM-separated director brief rendering.

use serde_json::{Value, json};

use df_knowledge::memory::{
    EntityCard, EntityId, EntityKind, EntityStatus, FactKind, FactVisibility, InMemoryFactGraph,
    NewFact, WorldHistoryEntry,
};

use crate::story_blueprint::{foreshadow_surprises_at, pending_encounters_at, ready_surprises_at};

use super::super::world_charter::FactionRelationKind;
use super::{ArcHandoffBrief, ArcSummary, StoryRuntimeState, assert_fact_safe};

impl StoryRuntimeState {
    /// Archives the completed arc into world history and builds an [`ArcHandoffBrief`] for Arc N+1.
    pub fn archive_arc_for_sequel(
        &mut self,
        title: &str,
        outcome_summary: &str,
        graph: &mut InMemoryFactGraph,
        turn_seq: u64,
    ) -> ArcHandoffBrief {
        let world_end_min = self.world_clock.total_minutes();
        let mut surviving_npcs = Vec::new();
        let mut fallen_npcs = Vec::new();
        let mut surviving_npc_notes = Vec::new();
        let mut fallen_npc_notes = Vec::new();

        let mut npcs: Vec<&EntityCard> = graph
            .entities()
            .filter(|card| card.kind == EntityKind::Npc)
            .collect();
        npcs.sort_by(|left, right| left.id.cmp(&right.id));
        for card in npcs {
            match card.status {
                EntityStatus::Dead | EntityStatus::Destroyed => {
                    fallen_npcs.push(card.id.clone());
                    fallen_npc_notes.push(format!(
                        "{} [{}] ({}): {}",
                        card.display_name,
                        card.id,
                        card.status.key(),
                        card.summary
                    ));
                }
                _ => {
                    surviving_npcs.push(card.id.clone());
                    surviving_npc_notes.push(format!(
                        "{} [{}] ({}, attitude={}): {}",
                        card.display_name,
                        card.id,
                        card.status.key(),
                        card.attitude.key(),
                        card.summary
                    ));
                }
            }
        }

        let mut faction_shifts = Vec::new();
        let mut active_fronts = Vec::new();
        for front in &self.fronts {
            if front.active {
                let fired_count = front.portents.iter().filter(|p| p.fired).count();
                let summary = format!(
                    "{} (faction={}, urgency={}, portents={}/{}): {}",
                    front.name,
                    front.faction_id,
                    front.urgency,
                    fired_count,
                    front.portents.len(),
                    front.impending_doom
                );
                active_fronts.push(summary.clone());
                faction_shifts.push(format!("Active front: {summary}"));
            } else {
                let note = front.resolved_note.as_deref().unwrap_or("resolved in play");
                faction_shifts.push(format!(
                    "Resolved front '{}' (faction={}): {}",
                    front.name, front.faction_id, note
                ));
            }
        }
        for faction in &self.factions {
            faction_shifts.push(format!(
                "Faction '{}' (influence={}): desire={}",
                faction.name, faction.influence, faction.desire
            ));
        }

        let mut promise_facts: Vec<_> = graph
            .facts()
            .filter(|fact| fact.is_active() && fact.kind == FactKind::Promise)
            .collect();
        promise_facts.sort_by(|left, right| {
            right
                .salience
                .cmp(&left.salience)
                .then_with(|| left.id.cmp(&right.id))
        });
        let open_promises: Vec<String> =
            promise_facts.iter().map(|fact| fact.text.clone()).collect();

        let mut lead_facts: Vec<_> = graph
            .facts()
            .filter(|fact| fact.is_active() && fact.kind == FactKind::Lead)
            .collect();
        lead_facts.sort_by(|left, right| {
            right
                .salience
                .cmp(&left.salience)
                .then_with(|| left.id.cmp(&right.id))
        });
        let unresolved_leads: Vec<String> =
            lead_facts.iter().map(|fact| fact.text.clone()).collect();

        let trimmed_title = title.trim();
        let arc_title = if trimmed_title.is_empty() {
            format!("Arc {}", self.arc_number)
        } else {
            trimmed_title.to_owned()
        };
        let summary_text = outcome_summary.trim().to_owned();

        let latest_arc = ArcSummary {
            arc_number: self.arc_number,
            title: arc_title.clone(),
            outcome_summary: summary_text.clone(),
            surviving_npcs,
            fallen_npcs,
            faction_shifts: faction_shifts.clone(),
            open_promises: open_promises.clone(),
            world_end_min,
        };

        let history_id = format!("history:arc_{}", self.arc_number);
        let affected_faction_ids: Vec<EntityId> = self
            .factions
            .iter()
            .map(|faction| faction.id.clone())
            .collect();
        let history_entry = WorldHistoryEntry {
            id: history_id.clone(),
            era: format!("Arc {}", self.arc_number),
            title: arc_title.clone(),
            summary: if summary_text.is_empty() {
                format!("Concluded {}.", arc_title)
            } else {
                summary_text.clone()
            },
            years_ago: Some(0),
            affected_place_ids: if self.current_place_id.trim().is_empty() {
                Vec::new()
            } else {
                vec![self.current_place_id.clone()]
            },
            affected_faction_ids: affected_faction_ids.clone(),
            lingering_effects: faction_shifts,
            hooks_into_present: open_promises.clone(),
            visibility: FactVisibility::Public,
            salience: 5,
        };
        graph.record_history(history_entry);
        assert_fact_safe(
            graph,
            NewFact {
                id: Some(format!("fact:{history_id}")),
                kind: FactKind::History,
                text: format!(
                    "Arc {} ({}): {}",
                    self.arc_number,
                    arc_title,
                    if summary_text.is_empty() {
                        "concluded"
                    } else {
                        summary_text.as_str()
                    }
                ),
                subject_id: history_id,
                related_ids: affected_faction_ids,
                place_id: if self.current_place_id.trim().is_empty() {
                    None
                } else {
                    Some(self.current_place_id.clone())
                },
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 5,
                valid_from_world_min: world_end_min,
                created_turn: self.current_turn,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );

        let prior_arcs = self.archived_arcs.clone();
        self.archived_arcs.push(latest_arc.clone());
        self.arc_number = self.arc_number.saturating_add(1);
        self.epilogue_ready = false;
        self.turns_since_progress = 0;

        ArcHandoffBrief {
            next_arc_number: self.arc_number,
            region_name: self.charter.region_name.clone(),
            genre: self.charter.genre,
            world_end_min,
            weather: self.world_clock.weather.clone(),
            latest_arc,
            prior_arcs,
            surviving_npc_notes,
            fallen_npc_notes,
            active_fronts,
            unresolved_promises: open_promises,
            unresolved_leads,
        }
    }

    /// Renders a compact, cache-friendly JSON brief cleanly separated into `public` and `dm_only`.
    #[must_use]
    pub fn render_director_brief(&self) -> Value {
        let public_factions: Vec<Value> = self
            .factions
            .iter()
            .map(|faction| {
                let public_relations: Vec<Value> = faction
                    .relations
                    .iter()
                    .filter(|rel| rel.kind != FactionRelationKind::SecretlyInfiltrated)
                    .map(|rel| {
                        json!({
                            "target_faction_id": rel.target_faction_id,
                            "kind": rel.kind.key(),
                            "note": rel.note,
                        })
                    })
                    .collect();
                json!({
                    "id": faction.id,
                    "name": faction.name,
                    "desire": faction.desire,
                    "aesthetic_tell": faction.aesthetic_tell,
                    "home_place_id": faction.home_place_id,
                    "influence": faction.influence,
                    "relations": public_relations,
                })
            })
            .collect();

        let fired_portents: Vec<Value> = self
            .fronts
            .iter()
            .flat_map(|front| {
                front.portents.iter().filter(|p| p.fired).map(|portent| {
                    json!({
                        "front_id": front.id,
                        "stage": portent.stage,
                        "sign": portent.sign,
                        "place_id": portent.place_id,
                    })
                })
            })
            .collect();

        let public_clocks: Vec<Value> = self
            .clocks
            .iter()
            .filter(|clock| !clock.completed)
            .map(|clock| {
                json!({
                    "id": clock.id,
                    "name": clock.name,
                    "kind": clock.kind.key(),
                    "filled": clock.filled,
                    "segments": clock.segments,
                    "place_id": clock.place_id,
                })
            })
            .collect();

        let dm_factions: Vec<Value> = self
            .factions
            .iter()
            .map(|faction| {
                let secret_relations: Vec<Value> = faction
                    .relations
                    .iter()
                    .filter(|rel| rel.kind == FactionRelationKind::SecretlyInfiltrated)
                    .map(|rel| {
                        json!({
                            "target_faction_id": rel.target_faction_id,
                            "kind": rel.kind.key(),
                            "note": rel.note,
                        })
                    })
                    .collect();
                json!({
                    "id": faction.id,
                    "method": faction.method,
                    "leverage": faction.leverage,
                    "secret_relations": secret_relations,
                })
            })
            .collect();

        let dm_fronts: Vec<Value> = self
            .fronts
            .iter()
            .filter(|front| front.active)
            .map(|front| {
                let upcoming: Vec<Value> = front
                    .portents
                    .iter()
                    .filter(|p| !p.fired)
                    .map(|p| {
                        json!({
                            "stage": p.stage,
                            "sign": p.sign,
                            "place_id": p.place_id,
                        })
                    })
                    .collect();
                json!({
                    "id": front.id,
                    "name": front.name,
                    "faction_id": front.faction_id,
                    "urgency": front.urgency,
                    "upcoming_portents": upcoming,
                    "impending_doom": front.impending_doom,
                })
            })
            .collect();

        let dm_clock_consequences: Vec<Value> = self
            .clocks
            .iter()
            .filter(|clock| !clock.completed)
            .map(|clock| {
                json!({
                    "id": clock.id,
                    "on_fill_consequence": clock.on_fill_consequence,
                    "linked_front_id": clock.linked_front_id,
                })
            })
            .collect();

        let pending_encounters: Vec<Value> =
            pending_encounters_at(&self.encounters, &self.steering, &self.current_place_id)
                .into_iter()
                .map(|enc| {
                    json!({
                        "id": enc.id,
                        "kind": enc.kind.key(),
                        "setup": enc.setup,
                        "stakes": enc.stakes,
                        "trigger": enc.trigger,
                        "resolution_paths": enc.resolution_paths,
                    })
                })
                .collect();

        let foreshadow_surprises: Vec<Value> =
            foreshadow_surprises_at(&self.surprises, &self.steering, &self.current_place_id)
                .into_iter()
                .map(|surp| {
                    json!({
                        "id": surp.id,
                        "kind": surp.kind.key(),
                        "foreshadowing": surp.foreshadowing,
                    })
                })
                .collect();

        let ready_surprises: Vec<Value> =
            ready_surprises_at(&self.surprises, &self.steering, &self.current_place_id)
                .into_iter()
                .map(|surp| {
                    json!({
                        "id": surp.id,
                        "kind": surp.kind.key(),
                        "trigger_condition": surp.trigger_condition,
                        "truth_shift": surp.truth_shift,
                    })
                })
                .collect();

        json!({
            "public": {
                "arc_number": self.arc_number,
                "current_turn": self.current_turn,
                "current_place_id": self.current_place_id,
                "world_clock": {
                    "day": self.world_clock.day,
                    "hour": self.world_clock.hour,
                    "minute": self.world_clock.minute,
                    "period": self.world_clock.period().key(),
                    "weather": self.world_clock.weather,
                    "plate_line": self.world_clock.plate_time_weather_line(),
                },
                "charter": {
                    "region_name": self.charter.region_name,
                    "genre": self.charter.genre.key(),
                    "tone": self.charter.tone,
                    "unmistakable_wonder": self.charter.unmistakable_wonder,
                    "mundane_consequences": self.charter.mundane_consequences,
                    "active_tension": self.charter.active_tension,
                    "cultural_norms": self.charter.cultural_norms,
                    "world_rules": self.charter.world_rules,
                },
                "factions": public_factions,
                "fired_portents": fired_portents,
                "clocks": public_clocks,
            },
            "dm_only": {
                "faction_secrets": dm_factions,
                "active_fronts": dm_fronts,
                "clock_consequences": dm_clock_consequences,
                "pending_encounters": pending_encounters,
                "foreshadow_surprises": foreshadow_surprises,
                "ready_surprises": ready_surprises,
                "tension": self.steering.tension,
                "closing_questions": self.closing_questions,
                "epilogue_ready": self.epilogue_ready,
            }
        })
    }
}
