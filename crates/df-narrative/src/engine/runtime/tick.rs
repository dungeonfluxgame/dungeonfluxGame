//! Living world-clock ticks, off-screen NPC schedule moves, Front portent progression, clock
//! ticks, encounter resolution, and surprise triggers on [`StoryRuntimeState`].

use std::collections::BTreeSet;

use df_knowledge::memory::{
    EntityStatus, FactDelta, FactKind, FactVisibility, InMemoryFactGraph, NewFact,
    normalize_entity_id,
};

use crate::story_blueprint::StorySurprise;

use super::super::clock::{DayPeriod, LONG_REST_MINUTES, NpcScheduleMove, WorldTickOutcome};
use super::super::config::NarrativeEngineConfig;
use super::super::world_charter::{ClockFilled, ClockKind, FiredPortent};
use super::{StoryRuntimeState, assert_fact_safe};

impl StoryRuntimeState {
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

    fn apply_offscreen_schedules(
        &mut self,
        new_period: DayPeriod,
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
        fired_portents: &mut Vec<FiredPortent>,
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
