//! Deterministic JSON snapshot serialization, restoration, and secondary-index rebuilds.

use super::super::store::{MemoryError, StorageCause};
use super::super::types::{
    CanonicalFact, EntityCard, EntityDossier, FactId, NpcBelief, WitnessedBeat, WorldHistoryEntry,
    normalize_entity_id,
};
use super::{GraphSnapshot, InMemoryFactGraph, index_fact_bm25_into, push_unique};

impl InMemoryFactGraph {
    /// Serializes the entire graph snapshot to pretty JSON.
    pub fn snapshot_json(&self) -> Result<String, MemoryError> {
        serde_json::to_string_pretty(&self.to_snapshot()).map_err(|error| MemoryError::Storage {
            cause: StorageCause::Serialization,
            detail: error.to_string(),
        })
    }

    /// Restores a graph from JSON and rebuilds all secondary and BM25 indexes.
    pub fn from_snapshot_json(json: &str) -> Result<Self, MemoryError> {
        let snapshot: GraphSnapshot =
            serde_json::from_str(json).map_err(|error| MemoryError::Storage {
                cause: StorageCause::Deserialization,
                detail: error.to_string(),
            })?;
        Ok(Self::from_snapshot(snapshot))
    }

    pub(super) fn rebuild_alias_index(&mut self) {
        self.entity_aliases_to_id.clear();
        let mut cards: Vec<&EntityCard> = self.entities_by_id.values().collect();
        cards.sort_by(|left, right| left.id.cmp(&right.id));
        for card in cards {
            self.entity_aliases_to_id
                .insert(normalize_entity_id(&card.id), card.id.clone());
            let name_key = normalize_entity_id(&card.display_name);
            if !name_key.is_empty() {
                self.entity_aliases_to_id
                    .entry(name_key)
                    .or_insert_with(|| card.id.clone());
            }
            for alias in &card.aliases {
                let alias_key = normalize_entity_id(alias);
                if !alias_key.is_empty() {
                    self.entity_aliases_to_id
                        .entry(alias_key)
                        .or_insert_with(|| card.id.clone());
                }
            }
        }
    }

    pub(super) fn rebuild_all_indexes(&mut self) {
        self.rebuild_alias_index();
        self.digest_to_fact_id.clear();
        self.facts_by_entity.clear();
        self.facts_by_place.clear();
        self.facts_by_kind.clear();
        self.beliefs_by_holder.clear();
        self.beats_by_place.clear();
        self.bm25_postings.clear();
        self.bm25_doc_lengths.clear();

        let mut fact_ids: Vec<FactId> = self.facts_by_id.keys().cloned().collect();
        fact_ids.sort();
        for id in &fact_ids {
            let Some(fact) = self.facts_by_id.get(id) else {
                continue;
            };
            if fact.is_active() {
                self.digest_to_fact_id
                    .insert(fact.body_digest.clone(), id.clone());
            }
            push_unique(
                self.facts_by_entity
                    .entry(normalize_entity_id(&fact.subject_id))
                    .or_default(),
                id,
            );
            for related in &fact.related_ids {
                push_unique(
                    self.facts_by_entity
                        .entry(normalize_entity_id(related))
                        .or_default(),
                    id,
                );
            }
            if let Some(place_id) = &fact.place_id {
                push_unique(
                    self.facts_by_place
                        .entry(normalize_entity_id(place_id))
                        .or_default(),
                    id,
                );
            }
            push_unique(self.facts_by_kind.entry(fact.kind).or_default(), id);
            index_fact_bm25_into(&mut self.bm25_postings, &mut self.bm25_doc_lengths, fact);
        }

        let mut belief_ids: Vec<(&String, &NpcBelief)> = self.beliefs_by_id.iter().collect();
        belief_ids.sort_by(|left, right| left.0.cmp(right.0));
        for (id, belief) in belief_ids {
            push_unique(
                self.beliefs_by_holder
                    .entry(normalize_entity_id(&belief.holder_id))
                    .or_default(),
                id,
            );
        }

        let mut beat_ids: Vec<(&String, &WitnessedBeat)> = self.beats_by_id.iter().collect();
        beat_ids.sort_by(|left, right| left.0.cmp(right.0));
        for (id, beat) in beat_ids {
            push_unique(
                self.beats_by_place
                    .entry(normalize_entity_id(&beat.place_id))
                    .or_default(),
                id,
            );
        }
    }

    pub(super) fn to_snapshot(&self) -> GraphSnapshot {
        let mut entities: Vec<EntityCard> = self.entities_by_id.values().cloned().collect();
        entities.sort_by(|left, right| left.id.cmp(&right.id));

        let mut facts: Vec<CanonicalFact> = self.facts_by_id.values().cloned().collect();
        facts.sort_by(|left, right| left.id.cmp(&right.id));

        let mut beliefs: Vec<NpcBelief> = self.beliefs_by_id.values().cloned().collect();
        beliefs.sort_by(|left, right| left.id.cmp(&right.id));

        let mut history: Vec<WorldHistoryEntry> = self.history_by_id.values().cloned().collect();
        history.sort_by(|left, right| left.id.cmp(&right.id));

        let mut beats: Vec<WitnessedBeat> = self.beats_by_id.values().cloned().collect();
        beats.sort_by(|left, right| left.id.cmp(&right.id));

        let mut dossiers: Vec<EntityDossier> = self
            .dossiers_by_entity
            .values()
            .flat_map(|list| list.iter().cloned())
            .collect();
        dossiers.sort_by(|left, right| {
            left.entity_id
                .cmp(&right.entity_id)
                .then_with(|| left.audience_tier.cmp(&right.audience_tier))
        });

        GraphSnapshot {
            entities,
            facts,
            beliefs,
            history,
            beats,
            dossiers,
            next_fact_seq: self.next_fact_seq,
            highest_turn_seq: self.highest_turn_seq,
            rewind_log: self.rewind_log.clone(),
        }
    }

    pub(super) fn from_snapshot(snapshot: GraphSnapshot) -> Self {
        let mut graph = Self {
            next_fact_seq: snapshot.next_fact_seq,
            highest_turn_seq: snapshot.highest_turn_seq,
            rewind_log: snapshot.rewind_log,
            ..Self::default()
        };
        for card in snapshot.entities {
            graph.entities_by_id.insert(card.id.clone(), card);
        }
        for fact in snapshot.facts {
            graph.facts_by_id.insert(fact.id.clone(), fact);
        }
        for belief in snapshot.beliefs {
            graph.beliefs_by_id.insert(belief.id.clone(), belief);
        }
        for entry in snapshot.history {
            graph.history_by_id.insert(entry.id.clone(), entry);
        }
        for beat in snapshot.beats {
            graph.beats_by_id.insert(beat.id.clone(), beat);
        }
        for dossier in snapshot.dossiers {
            let key = normalize_entity_id(&dossier.entity_id);
            graph
                .dossiers_by_entity
                .entry(key)
                .or_default()
                .push(dossier);
        }
        graph.prune_rewind_log();
        graph.rebuild_all_indexes();
        graph
    }
}
