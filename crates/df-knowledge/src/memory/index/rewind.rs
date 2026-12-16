//! Deterministic turn-sequence rewind and bounded rewind-log maintenance.

use std::collections::HashSet;

use super::super::types::{FactId, FactStatus};
use super::{InMemoryFactGraph, RewindAction, RewindEntry};

const MAX_REWIND_TURN_SEQS: usize = 64;

impl InMemoryFactGraph {
    /// Deterministically rewinds all facts, beliefs, beats, and entity mutations to `max_seq`.
    pub fn rewind_to_turn_seq(&mut self, max_seq: u64) {
        let mut removed_fact_ids = HashSet::new();
        self.facts_by_id.retain(|id, fact| {
            if fact.source_turn_seq > max_seq {
                removed_fact_ids.insert(id.clone());
                false
            } else {
                true
            }
        });
        self.beliefs_by_id
            .retain(|_, belief| belief.source_turn_seq <= max_seq);
        self.beats_by_id
            .retain(|_, beat| beat.source_turn_seq <= max_seq);

        while let Some(entry) = self.rewind_log.last() {
            if entry.turn_seq <= max_seq {
                break;
            }
            let Some(entry) = self.rewind_log.pop() else {
                break;
            };
            self.undo_rewind_action(entry.action);
        }

        // Un-supersede any surviving fact whose successor was dropped during rewind.
        let surviving_fact_ids: HashSet<FactId> = self.facts_by_id.keys().cloned().collect();
        for fact in self.facts_by_id.values_mut() {
            if let Some(successor) = &fact.superseded_by
                && (removed_fact_ids.contains(successor) || !surviving_fact_ids.contains(successor))
            {
                fact.status = FactStatus::Active;
                fact.valid_until_world_min = None;
                fact.superseded_by = None;
            }
        }

        self.highest_turn_seq = self
            .facts_by_id
            .values()
            .map(|fact| fact.source_turn_seq)
            .chain(self.beliefs_by_id.values().map(|b| b.source_turn_seq))
            .chain(self.beats_by_id.values().map(|b| b.source_turn_seq))
            .chain(self.rewind_log.iter().map(|entry| entry.turn_seq))
            .max()
            .unwrap_or(0)
            .min(max_seq);

        self.rebuild_all_indexes();
    }

    pub(super) fn push_rewind(&mut self, turn_seq: u64, action: RewindAction) {
        let seq = self.highest_turn_seq.max(turn_seq);
        self.highest_turn_seq = seq;
        let seq_changed = self
            .rewind_log
            .last()
            .is_none_or(|last| last.turn_seq != seq);
        self.rewind_log.push(RewindEntry {
            turn_seq: seq,
            action,
        });
        if seq_changed {
            self.prune_rewind_log();
        }
    }

    pub(super) fn prune_rewind_log(&mut self) {
        if self.rewind_log.len() <= MAX_REWIND_TURN_SEQS {
            return;
        }
        let mut distinct_seqs = 0_usize;
        let mut prev_seq: Option<u64> = None;
        let mut keep_from = 0_usize;
        for (idx, entry) in self.rewind_log.iter().enumerate().rev() {
            if prev_seq != Some(entry.turn_seq) {
                distinct_seqs += 1;
                if distinct_seqs > MAX_REWIND_TURN_SEQS {
                    keep_from = idx + 1;
                    break;
                }
                prev_seq = Some(entry.turn_seq);
            }
        }
        if keep_from > 0 {
            self.rewind_log.drain(..keep_from);
        }
    }

    fn undo_rewind_action(&mut self, action: RewindAction) {
        match action {
            RewindAction::Entity {
                entity_id,
                previous,
            } => {
                if let Some(card) = previous {
                    self.entities_by_id.insert(entity_id, *card);
                } else {
                    self.entities_by_id.remove(&entity_id);
                }
            }
            RewindAction::FactState {
                fact_id,
                previous_status,
                previous_valid_until_world_min,
                previous_superseded_by,
                previous_visibility,
                previous_witness_ids,
            } => {
                if let Some(fact) = self.facts_by_id.get_mut(&fact_id) {
                    fact.status = previous_status;
                    fact.valid_until_world_min = previous_valid_until_world_min;
                    fact.superseded_by = previous_superseded_by;
                    fact.visibility = previous_visibility;
                    fact.witness_ids = previous_witness_ids;
                }
            }
            RewindAction::FactMerge {
                fact_id,
                previous_related_ids,
                previous_witness_ids,
                previous_salience,
                previous_had_embedding,
            } => {
                if let Some(fact) = self.facts_by_id.get_mut(&fact_id) {
                    fact.related_ids = previous_related_ids;
                    fact.witness_ids = previous_witness_ids;
                    fact.salience = previous_salience;
                    if !previous_had_embedding {
                        fact.embedding = None;
                    }
                }
            }
            RewindAction::BeliefActive {
                belief_id,
                previous_active,
            } => {
                if let Some(belief) = self.beliefs_by_id.get_mut(&belief_id) {
                    belief.active = previous_active;
                }
            }
            RewindAction::History {
                history_id,
                previous,
            } => {
                if let Some(entry) = previous {
                    self.history_by_id.insert(history_id, entry);
                } else {
                    self.history_by_id.remove(&history_id);
                }
            }
            RewindAction::Dossier {
                entity_id,
                audience_tier,
                previous,
            } => {
                if let Some(list) = self.dossiers_by_entity.get_mut(&entity_id) {
                    list.retain(|item| item.audience_tier != audience_tier);
                    if let Some(prev) = previous {
                        list.push(prev);
                    }
                    if list.is_empty() {
                        self.dossiers_by_entity.remove(&entity_id);
                    }
                }
            }
        }
    }
}
