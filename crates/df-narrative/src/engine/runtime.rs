//! Unified Narrative Engine v2 runtime state, lossless Turn-0 commit, living world-clock ticks,
//! sequel arc handoff, and public/DM-separated director briefs.
//!
//! Pure deterministic state transitions over [`StoryRuntimeState`] and [`InMemoryFactGraph`] with
//! no I/O, no wall-clock reads, and no model calls.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use df_knowledge::memory::{
    Attitude, BeliefConfidence, BeliefSource, EmotionalState, EmotionalTone, EntityCard, EntityId,
    EntityKind, EntityStatus, FactDelta, FactKind, FactVisibility, InMemoryFactGraph, NewFact,
    NpcBelief, WorldHistoryEntry, normalize_entity_id,
};

use crate::story_blueprint::{
    PlotSteeringState, StoryEncounter, StoryGenre, StorySurprise, foreshadow_surprises_at,
    pending_encounters_at, ready_surprises_at,
};

use super::clock::{
    LONG_REST_MINUTES, NpcScheduleMove, NpcScheduleSlot, WorldClock, WorldTickOutcome,
};
use super::config::NarrativeEngineConfig;
use super::world_charter::{
    ClockFilled, ClockKind, Faction, FactionRelationKind, ForgedWorldBlueprint, Front,
    NarrativeClock, WorldCharter,
};

/// Archived canonical outcome of one completed story arc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcSummary {
    pub arc_number: u32,
    pub title: String,
    pub outcome_summary: String,
    #[serde(default)]
    pub surviving_npcs: Vec<EntityId>,
    #[serde(default)]
    pub fallen_npcs: Vec<EntityId>,
    #[serde(default)]
    pub faction_shifts: Vec<String>,
    #[serde(default)]
    pub open_promises: Vec<String>,
    pub world_end_min: u64,
}

/// Sequel handoff packet serialized into Arc N+1's Forge prompt so history and fates carry forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArcHandoffBrief {
    pub next_arc_number: u32,
    pub region_name: String,
    pub genre: StoryGenre,
    pub world_end_min: u64,
    pub weather: String,
    pub latest_arc: ArcSummary,
    #[serde(default)]
    pub prior_arcs: Vec<ArcSummary>,
    #[serde(default)]
    pub surviving_npc_notes: Vec<String>,
    #[serde(default)]
    pub fallen_npc_notes: Vec<String>,
    #[serde(default)]
    pub active_fronts: Vec<String>,
    #[serde(default)]
    pub unresolved_promises: Vec<String>,
    #[serde(default)]
    pub unresolved_leads: Vec<String>,
}

/// Authoritative narrative runtime state for a session, persisted across saves and arcs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoryRuntimeState {
    pub charter: WorldCharter,
    pub factions: Vec<Faction>,
    pub fronts: Vec<Front>,
    pub clocks: Vec<NarrativeClock>,
    pub world_clock: WorldClock,
    pub npc_schedules: Vec<NpcScheduleSlot>,
    pub encounters: Vec<StoryEncounter>,
    pub surprises: Vec<StorySurprise>,
    pub steering: PlotSteeringState,
    pub closing_questions: Vec<String>,
    pub arc_number: u32,
    pub archived_arcs: Vec<ArcSummary>,
    pub current_turn: u32,
    pub current_place_id: EntityId,
    pub turns_in_place: u32,
    pub turns_since_progress: u32,
    pub epilogue_ready: bool,
}

impl Default for StoryRuntimeState {
    fn default() -> Self {
        Self {
            charter: WorldCharter::default(),
            factions: Vec::new(),
            fronts: Vec::new(),
            clocks: Vec::new(),
            world_clock: WorldClock::default(),
            npc_schedules: Vec::new(),
            encounters: Vec::new(),
            surprises: Vec::new(),
            steering: PlotSteeringState::default(),
            closing_questions: Vec::new(),
            arc_number: 1,
            archived_arcs: Vec::new(),
            current_turn: 0,
            current_place_id: String::new(),
            turns_in_place: 0,
            turns_since_progress: 0,
            epilogue_ready: false,
        }
    }
}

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

    /// Advances in-world time, moves off-screen scheduled NPCs, advances active Fronts on long
    /// rests, long travel, or stalled pacing, and gently decays tension on calm turns.
    pub fn tick_world_time(
        &mut self,
        minutes: u32,
        weather: Option<String>,
        graph: &mut InMemoryFactGraph,
        config: &NarrativeEngineConfig,
        turn_seq: u64,
    ) -> WorldTickOutcome {
        let cfg = config.clone().sanitized();
        let advance = self.world_clock.advance(minutes, weather);
        let new_total_min = advance.new_total_min;
        let new_period = advance.new_period;

        let mut moved_npcs = Vec::new();
        let mut fired_portents = Vec::new();
        let mut due_prompt_cues = Vec::new();

        if advance.period_changed {
            due_prompt_cues.push(format!(
                "Time advances to {} ({}).",
                new_period.readable_name(),
                self.world_clock.plate_time_weather_line(),
            ));
        }
        if advance.weather_changed {
            due_prompt_cues.push(format!("Weather shifts to {}.", advance.weather));
        }

        if cfg.world_clock_bridge {
            self.apply_offscreen_schedules(
                new_period,
                new_total_min,
                turn_seq,
                graph,
                &mut moved_npcs,
                &mut due_prompt_cues,
            );

            let front_ticks = self.compute_front_ticks(minutes, &cfg);
            if front_ticks > 0 {
                self.advance_active_fronts(
                    front_ticks,
                    new_total_min,
                    turn_seq,
                    graph,
                    &mut fired_portents,
                    &mut due_prompt_cues,
                );
            }
        }

        if fired_portents.is_empty() {
            self.steering.decay_tension(cfg.tension_decay_calm_turn);
            let _ = graph.settle_npc_emotions(self.current_turn, cfg.emotion_decay_turns);
        }

        WorldTickOutcome {
            advance,
            moved_npcs,
            fired_portents,
            due_prompt_cues,
        }
    }

    /// Applies a signed segment delta to a named clock and commits fill consequences to `graph`.
    pub fn apply_clock_delta(
        &mut self,
        clock_id: &str,
        delta: i8,
        graph: &mut InMemoryFactGraph,
        turn_seq: u64,
    ) -> Option<ClockFilled> {
        let target_norm = normalize_entity_id(clock_id);
        let clock = self
            .clocks
            .iter_mut()
            .find(|item| normalize_entity_id(&item.id) == target_norm)?;
        if delta != 0 {
            self.turns_since_progress = 0;
        }
        let filled = clock.tick(delta)?;

        let world_min = self.world_clock.total_minutes();
        if let Some(mut card) = graph.entity(&filled.clock_id).cloned() {
            card.status = EntityStatus::Resolved;
            card.updated_turn = self.current_turn;
            graph.upsert_entity(card);
        }
        let mut related_ids = Vec::new();
        if let Some(front_id) = &filled.linked_front_id {
            related_ids.push(front_id.clone());
        }
        let text = format!(
            "Clock '{}' filled ({}/{}): {}",
            filled.name, filled.segments, filled.segments, filled.on_fill_consequence
        );
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Event,
                text,
                subject_id: filled.clock_id.clone(),
                related_ids,
                place_id: filled.place_id.clone(),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 4,
                valid_from_world_min: world_min,
                created_turn: self.current_turn,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
        if filled.kind == ClockKind::Danger {
            self.steering.bump_tension(15);
        }
        Some(filled)
    }

    /// Marks an encounter resolved in [`PlotSteeringState`] and records its outcome in `graph`.
    pub fn mark_encounter_resolved(
        &mut self,
        encounter_id: &str,
        outcome_summary: &str,
        graph: &mut InMemoryFactGraph,
        turn_seq: u64,
    ) {
        self.steering.mark_encounter_resolved(encounter_id);
        self.turns_since_progress = 0;

        let matched = self
            .encounters
            .iter()
            .find(|encounter| encounter.id == encounter_id);
        let place_id = matched
            .map(|encounter| encounter.where_id.clone())
            .or_else(|| {
                if self.current_place_id.trim().is_empty() {
                    None
                } else {
                    Some(self.current_place_id.clone())
                }
            });
        let related_ids = matched
            .map(|encounter| encounter.participants.clone())
            .unwrap_or_default();
        let trimmed = outcome_summary.trim();
        let text = if trimmed.is_empty() {
            format!("Encounter '{encounter_id}' was resolved.")
        } else {
            format!("Encounter '{encounter_id}' resolved: {trimmed}")
        };
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Event,
                text,
                subject_id: encounter_id.to_owned(),
                related_ids,
                place_id,
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 4,
                valid_from_world_min: self.world_clock.total_minutes(),
                created_turn: self.current_turn,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
    }

    /// Springs a planned surprise once, updates tension, and commits its truth shift to `graph`.
    pub fn trigger_surprise(
        &mut self,
        surprise_id: &str,
        graph: &mut InMemoryFactGraph,
        turn_seq: u64,
    ) -> Option<StorySurprise> {
        if self.steering.is_surprise_sprung(surprise_id) {
            return None;
        }
        let surprise = self
            .surprises
            .iter()
            .find(|item| item.id == surprise_id)?
            .clone();
        self.steering.mark_surprise_sprung(&surprise.id);
        self.steering.bump_tension(15);
        self.turns_since_progress = 0;

        let text = if surprise.truth_shift.trim().is_empty() {
            format!("Surprise '{}' sprang into play.", surprise.id)
        } else {
            surprise.truth_shift.clone()
        };
        assert_fact_safe(
            graph,
            NewFact {
                id: None,
                kind: FactKind::Event,
                text,
                subject_id: surprise.id.clone(),
                related_ids: surprise.affected_characters.clone(),
                place_id: Some(surprise.reveal_scene.clone()),
                witness_ids: Vec::new(),
                visibility: FactVisibility::Public,
                salience: 5,
                valid_from_world_min: self.world_clock.total_minutes(),
                created_turn: self.current_turn,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            },
        );
        Some(surprise)
    }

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

    fn apply_offscreen_schedules(
        &mut self,
        new_period: super::clock::DayPeriod,
        new_total_min: u64,
        turn_seq: u64,
        graph: &mut InMemoryFactGraph,
        moved_npcs: &mut Vec<NpcScheduleMove>,
        due_prompt_cues: &mut Vec<String>,
    ) {
        let current_place_norm = normalize_entity_id(&self.current_place_id);
        let mut processed_npcs = BTreeSet::new();

        for slot in &self.npc_schedules {
            if slot.period != new_period {
                continue;
            }
            let npc_norm = normalize_entity_id(&slot.npc_id);
            if !processed_npcs.insert(npc_norm) {
                continue;
            }
            let Some(card) = graph.entity(&slot.npc_id).cloned() else {
                continue;
            };
            if !matches!(card.status, EntityStatus::Alive | EntityStatus::Active) {
                continue;
            }
            let current_loc_norm = card
                .location_id
                .as_deref()
                .map(normalize_entity_id)
                .unwrap_or_default();
            // Never teleport an NPC who is currently on-screen with the party.
            if !current_place_norm.is_empty() && current_loc_norm == current_place_norm {
                continue;
            }
            let dest_norm = normalize_entity_id(&slot.place_id);
            if dest_norm.is_empty() || current_loc_norm == dest_norm {
                continue;
            }

            let move_delta = FactDelta::MoveEntity {
                entity_id: card.id.clone(),
                place_id: slot.place_id.clone(),
                turn: self.current_turn,
            };
            if graph.apply_delta(move_delta).is_ok() {
                let activity = slot.activity.trim();
                let text = if activity.is_empty() {
                    format!(
                        "{} moved to {} during {}.",
                        card.display_name,
                        slot.place_id,
                        new_period.readable_name()
                    )
                } else {
                    format!(
                        "{} moved to {} during {} ({}).",
                        card.display_name,
                        slot.place_id,
                        new_period.readable_name(),
                        activity
                    )
                };
                assert_fact_safe(
                    graph,
                    NewFact {
                        id: None,
                        kind: FactKind::Event,
                        text,
                        subject_id: card.id.clone(),
                        related_ids: Vec::new(),
                        place_id: Some(slot.place_id.clone()),
                        witness_ids: Vec::new(),
                        visibility: FactVisibility::Public,
                        salience: 2,
                        valid_from_world_min: new_total_min,
                        created_turn: self.current_turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    },
                );
                if !current_place_norm.is_empty() && dest_norm == current_place_norm {
                    due_prompt_cues.push(format!(
                        "{} arrives at {} on their {} routine.",
                        card.display_name,
                        slot.place_id,
                        new_period.readable_name()
                    ));
                }
                moved_npcs.push(NpcScheduleMove {
                    npc_id: card.id,
                    from_place_id: card.location_id,
                    to_place_id: slot.place_id.clone(),
                    period: new_period,
                    activity: slot.activity.clone(),
                });
            }
        }
    }

    fn compute_front_ticks(&mut self, minutes: u32, cfg: &NarrativeEngineConfig) -> u8 {
        if minutes >= LONG_REST_MINUTES {
            cfg.long_rest_front_ticks
        } else if minutes >= cfg.travel_front_threshold_min {
            1
        } else if self.turns_since_progress >= u32::from(cfg.stall_turns_world_move) {
            self.turns_since_progress = 0;
            1
        } else {
            0
        }
    }

    fn advance_active_fronts(
        &mut self,
        front_ticks: u8,
        new_total_min: u64,
        turn_seq: u64,
        graph: &mut InMemoryFactGraph,
        fired_portents: &mut Vec<super::world_charter::FiredPortent>,
        due_prompt_cues: &mut Vec<String>,
    ) {
        for front in &mut self.fronts {
            if !front.active {
                continue;
            }
            for portent in front.advance(front_ticks) {
                let text = if portent.doom_triggered {
                    format!(
                        "Grim portent [{} stage {}]: {} Impending doom unfolds: {}",
                        portent.front_name, portent.stage, portent.sign, front.impending_doom
                    )
                } else {
                    format!(
                        "Grim portent [{} stage {}]: {}",
                        portent.front_name, portent.stage, portent.sign
                    )
                };
                assert_fact_safe(
                    graph,
                    NewFact {
                        id: None,
                        kind: FactKind::Event,
                        text: text.clone(),
                        subject_id: portent.front_id.clone(),
                        related_ids: vec![portent.faction_id.clone()],
                        place_id: portent.place_id.clone(),
                        witness_ids: Vec::new(),
                        visibility: FactVisibility::Public,
                        salience: 4,
                        valid_from_world_min: new_total_min,
                        created_turn: self.current_turn,
                        source_turn_seq: turn_seq,
                        reveal_conditions: None,
                        embedding: None,
                    },
                );
                due_prompt_cues.push(text);
                self.steering
                    .bump_tension(if portent.doom_triggered { 20 } else { 10 });
                fired_portents.push(portent);
            }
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

fn assert_fact_safe(graph: &mut InMemoryFactGraph, fact: NewFact) {
    if fact.text.trim().is_empty() || fact.subject_id.trim().is_empty() {
        return;
    }
    // Empty inputs are already guarded above; duplicate digests are merged by `assert_fact`.
    let _ = graph.assert_fact(fact);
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
