//! In-memory bi-temporal fact graph with fast rebuilt secondary and BM25 lexical indexes.
//!
//! All state serializes cleanly to JSON via a compact snapshot representation and deterministically
//! rebuilds every secondary index on load or rewind.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::store::{MemoryError, StorageCause};
use super::types::{
    Attitude, CanonicalFact, EmotionalTone, EntityCard, EntityDossier, EntityId, EntityKind,
    EntityStatus, FactDelta, FactId, FactKind, FactStatus, FactVisibility, MemoryAudience, NewFact,
    NpcBelief, WitnessedBeat, WorldHistoryEntry, compute_digest_set_hash, compute_fact_digest,
    contains_entity_id, normalize_entity_id,
};

const MINIMUM_RAPPORT: i16 = -100;
const MAXIMUM_RAPPORT: i16 = 100;
const FRIENDLY_RAPPORT_THRESHOLD: i16 = 45;
const WARM_RAPPORT_THRESHOLD: i16 = 15;
const GUARDED_RAPPORT_THRESHOLD: i16 = -15;
const HOSTILE_RAPPORT_THRESHOLD: i16 = -45;

struct EmotionShiftInput {
    entity_id: EntityId,
    emotion: EmotionalTone,
    intensity: u8,
    underlying_feeling: Option<String>,
    triggered_by: Option<String>,
    rapport_delta: i16,
    target_hero_id: Option<EntityId>,
    hero_feeling: Option<String>,
    turn: u32,
}

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "were", "was", "are", "have",
    "has", "had", "not", "but", "you", "your", "his", "her", "its", "our", "they", "them", "their",
    "she", "him", "who", "what", "when", "where", "about", "there", "here", "been", "will",
    "would", "could", "should", "than", "then",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RewindAction {
    Entity {
        entity_id: EntityId,
        previous: Option<Box<EntityCard>>,
    },
    FactState {
        fact_id: FactId,
        previous_status: FactStatus,
        previous_valid_until_world_min: Option<u64>,
        previous_superseded_by: Option<FactId>,
        previous_visibility: FactVisibility,
        previous_witness_ids: Vec<EntityId>,
    },
    BeliefActive {
        belief_id: String,
        previous_active: bool,
    },
    History {
        history_id: String,
        previous: Option<WorldHistoryEntry>,
    },
    Dossier {
        entity_id: EntityId,
        audience_tier: String,
        previous: Option<EntityDossier>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RewindEntry {
    turn_seq: u64,
    action: RewindAction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GraphSnapshot {
    #[serde(default)]
    entities: Vec<EntityCard>,
    #[serde(default)]
    facts: Vec<CanonicalFact>,
    #[serde(default)]
    beliefs: Vec<NpcBelief>,
    #[serde(default)]
    history: Vec<WorldHistoryEntry>,
    #[serde(default)]
    beats: Vec<WitnessedBeat>,
    #[serde(default)]
    dossiers: Vec<EntityDossier>,
    #[serde(default)]
    next_fact_seq: u64,
    #[serde(default)]
    highest_turn_seq: u64,
    #[serde(default)]
    rewind_log: Vec<RewindEntry>,
}

/// Canonical in-memory entity, bi-temporal fact, belief, beat, and world-history graph.
#[derive(Debug, Clone, Default)]
pub struct InMemoryFactGraph {
    entities_by_id: HashMap<EntityId, EntityCard>,
    entity_aliases_to_id: HashMap<String, EntityId>,
    facts_by_id: HashMap<FactId, CanonicalFact>,
    digest_to_fact_id: HashMap<String, FactId>,
    facts_by_entity: HashMap<EntityId, Vec<FactId>>,
    facts_by_place: HashMap<EntityId, Vec<FactId>>,
    facts_by_kind: HashMap<FactKind, Vec<FactId>>,
    beliefs_by_id: HashMap<String, NpcBelief>,
    beliefs_by_holder: HashMap<EntityId, Vec<String>>,
    beats_by_id: HashMap<String, WitnessedBeat>,
    beats_by_place: HashMap<EntityId, Vec<String>>,
    dossiers_by_entity: HashMap<EntityId, Vec<EntityDossier>>,
    history_by_id: HashMap<String, WorldHistoryEntry>,
    bm25_postings: HashMap<String, Vec<(FactId, u32)>>,
    bm25_doc_lengths: HashMap<FactId, u32>,
    next_fact_seq: u64,
    highest_turn_seq: u64,
    rewind_log: Vec<RewindEntry>,
}

impl Serialize for InMemoryFactGraph {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_snapshot().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for InMemoryFactGraph {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let snapshot = GraphSnapshot::deserialize(deserializer)?;
        Ok(Self::from_snapshot(snapshot))
    }
}

impl InMemoryFactGraph {
    /// Creates an empty bi-temporal fact graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one atomic [`FactDelta`] to the graph, returning any newly committed [`FactId`].
    pub fn apply_delta(&mut self, delta: FactDelta) -> Result<Option<FactId>, MemoryError> {
        match delta {
            FactDelta::UpsertEntity(card) => {
                let seq = self.effective_turn_seq(u64::from(card.updated_turn));
                self.upsert_entity_at_seq(card, seq);
                Ok(None)
            }
            FactDelta::AssertFact(new_fact) => self.assert_fact(new_fact).map(Some),
            FactDelta::SupersedeFact {
                old_fact_id,
                new_fact,
                world_min,
            } => self
                .supersede_fact(&old_fact_id, new_fact, world_min)
                .map(Some),
            FactDelta::ResolveFact {
                fact_id,
                world_min,
                resolution_note,
            } => self.resolve_fact(&fact_id, world_min, resolution_note),
            FactDelta::MoveEntity {
                entity_id,
                place_id,
                turn,
            } => {
                self.move_entity(&entity_id, &place_id, turn)?;
                Ok(None)
            }
            FactDelta::SetEntityStatus {
                entity_id,
                status,
                reason,
                turn,
                world_min,
            } => self
                .set_entity_status(&entity_id, status, &reason, turn, world_min)
                .map(Some),
            FactDelta::UpdateEntityEmotion {
                entity_id,
                emotion,
                intensity,
                underlying_feeling,
                triggered_by,
                rapport_delta,
                target_hero_id,
                hero_feeling,
                turn,
            } => {
                self.update_entity_emotion(EmotionShiftInput {
                    entity_id,
                    emotion,
                    intensity,
                    underlying_feeling,
                    triggered_by,
                    rapport_delta,
                    target_hero_id,
                    hero_feeling,
                    turn,
                })?;
                Ok(None)
            }
            FactDelta::AddBelief(belief) => {
                self.add_belief(belief);
                Ok(None)
            }
            FactDelta::InvalidateBelief { belief_id } => {
                self.invalidate_belief(&belief_id)?;
                Ok(None)
            }
            FactDelta::RevealSecret {
                fact_id,
                to_entity_ids,
                turn,
            } => {
                self.reveal_secret(&fact_id, &to_entity_ids, turn)?;
                Ok(None)
            }
            FactDelta::RecordHistory(entry) => {
                self.record_history(entry);
                Ok(None)
            }
            FactDelta::RecordBeat(beat) => {
                self.record_beat(beat);
                Ok(None)
            }
        }
    }

    /// Applies a batch of deltas in order, collecting every asserted or superseded [`FactId`].
    pub fn apply_deltas(&mut self, deltas: Vec<FactDelta>) -> Result<Vec<FactId>, MemoryError> {
        let mut created = Vec::new();
        for delta in deltas {
            if let Some(fact_id) = self.apply_delta(delta)? {
                created.push(fact_id);
            }
        }
        Ok(created)
    }

    /// Inserts or updates a canonical [`EntityCard`] and refreshes its alias lookup index.
    pub fn upsert_entity(&mut self, card: EntityCard) {
        let seq = self.effective_turn_seq(u64::from(card.updated_turn));
        self.upsert_entity_at_seq(card, seq);
    }

    fn upsert_entity_at_seq(&mut self, card: EntityCard, turn_seq: u64) {
        let id = card.id.clone();
        let previous = self.entities_by_id.insert(id.clone(), card).map(Box::new);
        self.rewind_log.push(RewindEntry {
            turn_seq,
            action: RewindAction::Entity {
                entity_id: id.clone(),
                previous,
            },
        });
        self.rebuild_alias_index();
    }

    /// Resolves an exact entity id or case-insensitive display name or alias to its canonical id.
    #[must_use]
    pub fn resolve_entity_id(&self, name_or_id: &str) -> Option<&str> {
        if self.entities_by_id.contains_key(name_or_id) {
            return self
                .entities_by_id
                .get(name_or_id)
                .map(|card| card.id.as_str());
        }
        let key = normalize_entity_id(name_or_id);
        self.entity_aliases_to_id.get(&key).map(String::as_str)
    }

    /// Returns the canonical [`EntityCard`] for `id` (exact or alias-resolved).
    #[must_use]
    pub fn entity(&self, id: &str) -> Option<&EntityCard> {
        let resolved = self.resolve_entity_id(id)?;
        self.entities_by_id.get(resolved)
    }

    /// Iterates over all stored entity cards.
    pub fn entities(&self) -> impl Iterator<Item = &EntityCard> {
        self.entities_by_id.values()
    }

    /// Gently settles NPC emotional spikes back toward each character's baseline mood.
    ///
    /// Records rewind entries for every modified NPC card so [`Self::rewind_to_turn_seq`] remains
    /// lossless. Returns the number of NPC cards whose live emotional state changed.
    pub fn settle_npc_emotions(&mut self, current_turn: u32, decay_turns: u8) -> usize {
        let mut npc_ids: Vec<EntityId> = self
            .entities_by_id
            .values()
            .filter(|card| card.kind == EntityKind::Npc)
            .map(|card| card.id.clone())
            .collect();
        npc_ids.sort();

        let mut settled_count = 0usize;
        let turn_seq = self.highest_turn_seq.max(u64::from(current_turn));
        for id in npc_ids {
            let Some(card) = self.entities_by_id.get_mut(&id) else {
                continue;
            };
            let baseline = card
                .backstory_profile
                .as_ref()
                .map_or(EmotionalTone::Calm, |profile| profile.baseline_mood);
            let mut candidate = card.emotional_state.clone();
            if candidate.settle_toward_baseline(baseline, current_turn, decay_turns) {
                let previous = Some(Box::new(card.clone()));
                card.emotional_state = candidate;
                card.updated_turn = current_turn;
                self.rewind_log.push(RewindEntry {
                    turn_seq,
                    action: RewindAction::Entity {
                        entity_id: id,
                        previous,
                    },
                });
                settled_count += 1;
            }
        }
        if settled_count > 0 {
            self.highest_turn_seq = self.highest_turn_seq.max(turn_seq);
        }
        settled_count
    }

    /// Returns all entities currently located at `place_id`, sorted deterministically by id.
    #[must_use]
    pub fn entities_at_place(&self, place_id: &str) -> Vec<&EntityCard> {
        let target = self
            .resolve_entity_id(place_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(place_id));
        let mut out: Vec<&EntityCard> = self
            .entities_by_id
            .values()
            .filter(|card| {
                card.location_id
                    .as_deref()
                    .is_some_and(|loc| normalize_entity_id(loc) == target)
            })
            .collect();
        out.sort_by(|left, right| left.id.cmp(&right.id));
        out
    }

    /// Appends a new canonical fact, deduplicating active facts by SHA-256 `body_digest`.
    pub fn assert_fact(&mut self, new_fact: NewFact) -> Result<FactId, MemoryError> {
        let trimmed_text = new_fact.text.trim();
        if trimmed_text.is_empty() {
            return Err(MemoryError::InvalidFactText);
        }
        let trimmed_subject = new_fact.subject_id.trim();
        if trimmed_subject.is_empty() {
            return Err(MemoryError::InvalidEntityId);
        }
        let subject_id = self
            .resolve_entity_id(trimmed_subject)
            .map(str::to_owned)
            .unwrap_or_else(|| trimmed_subject.to_owned());
        let place_id = new_fact.place_id.as_deref().and_then(|place| {
            let trimmed = place.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(
                    self.resolve_entity_id(trimmed)
                        .map(str::to_owned)
                        .unwrap_or_else(|| trimmed.to_owned()),
                )
            }
        });
        let digest = compute_fact_digest(
            new_fact.kind,
            &subject_id,
            trimmed_text,
            place_id.as_deref(),
        );

        if let Some(existing_id) = self.digest_to_fact_id.get(&digest).cloned()
            && let Some(existing) = self.facts_by_id.get_mut(&existing_id)
            && existing.is_active()
        {
            let mut merged_entities = Vec::new();
            for rel in new_fact.related_ids {
                if !rel.trim().is_empty() && !contains_entity_id(&existing.related_ids, &rel) {
                    existing.related_ids.push(rel.clone());
                    merged_entities.push(rel);
                }
            }
            for witness in new_fact.witness_ids {
                if !witness.trim().is_empty()
                    && !contains_entity_id(&existing.witness_ids, &witness)
                {
                    existing.witness_ids.push(witness);
                }
            }
            let clamped = new_fact.salience.clamp(1, 5);
            if clamped > existing.salience {
                existing.salience = clamped;
            }
            if existing.embedding.is_none() && new_fact.embedding.is_some() {
                existing.embedding = new_fact.embedding;
            }
            for entity_id in merged_entities {
                push_unique(
                    self.facts_by_entity
                        .entry(normalize_entity_id(&entity_id))
                        .or_default(),
                    &existing_id,
                );
            }
            return Ok(existing_id);
        }

        let id = match new_fact.id.filter(|value| !value.trim().is_empty()) {
            Some(explicit) => explicit,
            None => self.allocate_fact_id(),
        };
        self.highest_turn_seq = self.highest_turn_seq.max(new_fact.source_turn_seq);

        let related_ids: Vec<EntityId> = new_fact
            .related_ids
            .into_iter()
            .filter_map(|raw| {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return None;
                }
                Some(
                    self.resolve_entity_id(trimmed)
                        .map(str::to_owned)
                        .unwrap_or_else(|| trimmed.to_owned()),
                )
            })
            .collect();

        let fact = CanonicalFact {
            id: id.clone(),
            kind: new_fact.kind,
            status: FactStatus::Active,
            text: trimmed_text.to_owned(),
            subject_id,
            related_ids,
            place_id,
            witness_ids: new_fact.witness_ids,
            visibility: new_fact.visibility,
            salience: new_fact.salience.clamp(1, 5),
            valid_from_world_min: new_fact.valid_from_world_min,
            valid_until_world_min: None,
            created_turn: new_fact.created_turn,
            superseded_by: None,
            source_turn_seq: new_fact.source_turn_seq,
            reveal_conditions: new_fact.reveal_conditions,
            body_digest: digest,
            embedding: new_fact.embedding,
        };

        self.insert_fact_indexed(fact);
        Ok(id)
    }

    /// Supersedes an existing fact without deleting it, closing validity at `world_min`.
    pub fn supersede_fact(
        &mut self,
        old_fact_id: &str,
        mut new_fact: NewFact,
        world_min: u64,
    ) -> Result<FactId, MemoryError> {
        let Some(old_snapshot) = self.facts_by_id.get(old_fact_id).cloned() else {
            return Err(MemoryError::FactNotFound(old_fact_id.to_owned()));
        };
        if new_fact.valid_from_world_min == 0 {
            new_fact.valid_from_world_min = world_min;
        }
        let turn_seq = self.effective_turn_seq(new_fact.source_turn_seq);

        // Remove the old digest first so a revised fact with identical wording still inserts.
        if self
            .digest_to_fact_id
            .get(&old_snapshot.body_digest)
            .is_some_and(|existing| existing == old_fact_id)
        {
            self.digest_to_fact_id.remove(&old_snapshot.body_digest);
        }

        let new_id = match self.assert_fact(new_fact) {
            Ok(id) => id,
            Err(error) => {
                if old_snapshot.is_active() {
                    self.digest_to_fact_id
                        .insert(old_snapshot.body_digest, old_snapshot.id);
                }
                return Err(error);
            }
        };

        if let Some(old_fact) = self.facts_by_id.get_mut(old_fact_id) {
            self.rewind_log.push(RewindEntry {
                turn_seq,
                action: RewindAction::FactState {
                    fact_id: old_fact.id.clone(),
                    previous_status: old_fact.status,
                    previous_valid_until_world_min: old_fact.valid_until_world_min,
                    previous_superseded_by: old_fact.superseded_by.clone(),
                    previous_visibility: old_fact.visibility.clone(),
                    previous_witness_ids: old_fact.witness_ids.clone(),
                },
            });
            old_fact.status = FactStatus::Superseded;
            old_fact.valid_until_world_min = Some(world_min);
            old_fact.superseded_by = Some(new_id.clone());
        }

        Ok(new_id)
    }

    fn resolve_fact(
        &mut self,
        fact_id: &str,
        world_min: u64,
        resolution_note: Option<String>,
    ) -> Result<Option<FactId>, MemoryError> {
        let Some(existing) = self.facts_by_id.get(fact_id).cloned() else {
            return Err(MemoryError::FactNotFound(fact_id.to_owned()));
        };
        let turn_seq = self.highest_turn_seq;
        if let Some(fact) = self.facts_by_id.get_mut(fact_id) {
            self.rewind_log.push(RewindEntry {
                turn_seq,
                action: RewindAction::FactState {
                    fact_id: fact.id.clone(),
                    previous_status: fact.status,
                    previous_valid_until_world_min: fact.valid_until_world_min,
                    previous_superseded_by: fact.superseded_by.clone(),
                    previous_visibility: fact.visibility.clone(),
                    previous_witness_ids: fact.witness_ids.clone(),
                },
            });
            fact.status = FactStatus::Resolved;
            fact.valid_until_world_min = Some(world_min);
            if self
                .digest_to_fact_id
                .get(&fact.body_digest)
                .is_some_and(|mapped| mapped == fact_id)
            {
                self.digest_to_fact_id.remove(&fact.body_digest);
            }
        }

        if let Some(note) = resolution_note
            && !note.trim().is_empty()
        {
            let note_id = self.assert_fact(NewFact {
                id: None,
                kind: FactKind::Event,
                text: note,
                subject_id: existing.subject_id,
                related_ids: vec![existing.id],
                place_id: existing.place_id,
                witness_ids: existing.witness_ids,
                visibility: existing.visibility,
                salience: existing.salience,
                valid_from_world_min: world_min,
                created_turn: existing.created_turn,
                source_turn_seq: turn_seq,
                reveal_conditions: None,
                embedding: None,
            })?;
            return Ok(Some(note_id));
        }

        Ok(None)
    }

    fn move_entity(
        &mut self,
        entity_id: &str,
        place_id: &str,
        turn: u32,
    ) -> Result<(), MemoryError> {
        let Some(resolved_id) = self.resolve_entity_id(entity_id).map(str::to_owned) else {
            return Err(MemoryError::EntityNotFound(entity_id.to_owned()));
        };
        let resolved_place = self
            .resolve_entity_id(place_id)
            .map(str::to_owned)
            .unwrap_or_else(|| place_id.trim().to_owned());
        let turn_seq = self.effective_turn_seq(u64::from(turn));
        if let Some(card) = self.entities_by_id.get_mut(&resolved_id) {
            let previous = Some(Box::new(card.clone()));
            card.location_id = Some(resolved_place);
            card.updated_turn = turn;
            self.rewind_log.push(RewindEntry {
                turn_seq,
                action: RewindAction::Entity {
                    entity_id: resolved_id,
                    previous,
                },
            });
        }
        Ok(())
    }

    fn set_entity_status(
        &mut self,
        entity_id: &str,
        status: EntityStatus,
        reason: &str,
        turn: u32,
        world_min: u64,
    ) -> Result<FactId, MemoryError> {
        let Some(resolved_id) = self.resolve_entity_id(entity_id).map(str::to_owned) else {
            return Err(MemoryError::EntityNotFound(entity_id.to_owned()));
        };
        let turn_seq = self.effective_turn_seq(u64::from(turn));
        let (display_name, location_id) = match self.entities_by_id.get_mut(&resolved_id) {
            Some(card) => {
                let previous = Some(Box::new(card.clone()));
                card.status = status;
                card.updated_turn = turn;
                let info = (card.display_name.clone(), card.location_id.clone());
                self.rewind_log.push(RewindEntry {
                    turn_seq,
                    action: RewindAction::Entity {
                        entity_id: resolved_id.clone(),
                        previous,
                    },
                });
                info
            }
            None => return Err(MemoryError::EntityNotFound(entity_id.to_owned())),
        };
        let text = if reason.trim().is_empty() {
            format!("{display_name} status changed to {}.", status.key())
        } else {
            format!("{display_name} is {}: {}", status.key(), reason.trim())
        };
        self.assert_fact(NewFact {
            id: None,
            kind: FactKind::Condition,
            text,
            subject_id: resolved_id,
            related_ids: Vec::new(),
            place_id: location_id,
            witness_ids: Vec::new(),
            visibility: FactVisibility::Public,
            salience: 4,
            valid_from_world_min: world_min,
            created_turn: turn,
            source_turn_seq: turn_seq,
            reveal_conditions: None,
            embedding: None,
        })
    }

    fn update_entity_emotion(&mut self, input: EmotionShiftInput) -> Result<(), MemoryError> {
        let Some(resolved_id) = self.resolve_entity_id(&input.entity_id).map(str::to_owned) else {
            return Err(MemoryError::EntityNotFound(input.entity_id));
        };
        let resolved_hero_id = input.target_hero_id.as_deref().map(|raw_hero| {
            self.resolve_entity_id(raw_hero)
                .map(str::to_owned)
                .unwrap_or_else(|| raw_hero.to_owned())
        });
        let turn_seq = self.effective_turn_seq(u64::from(input.turn));
        let Some(card) = self.entities_by_id.get_mut(&resolved_id) else {
            return Err(MemoryError::EntityNotFound(resolved_id));
        };
        let previous = Some(Box::new(card.clone()));
        let hero_pair = resolved_hero_id
            .as_deref()
            .zip(input.hero_feeling.as_deref());
        card.emotional_state.apply_shift(
            input.emotion,
            input.intensity,
            input.underlying_feeling,
            input.triggered_by,
            hero_pair,
            input.turn,
        );
        card.rapport = card
            .rapport
            .saturating_add(input.rapport_delta)
            .clamp(MINIMUM_RAPPORT, MAXIMUM_RAPPORT);
        if card.rapport >= FRIENDLY_RAPPORT_THRESHOLD {
            card.attitude = Attitude::Friendly;
        } else if card.rapport >= WARM_RAPPORT_THRESHOLD {
            card.attitude = Attitude::Warm;
        } else if card.rapport <= HOSTILE_RAPPORT_THRESHOLD {
            card.attitude = Attitude::Hostile;
        } else if card.rapport <= GUARDED_RAPPORT_THRESHOLD {
            card.attitude = Attitude::Guarded;
        } else if input.rapport_delta != 0 {
            card.attitude = Attitude::Neutral;
        }
        card.updated_turn = input.turn;
        self.rewind_log.push(RewindEntry {
            turn_seq,
            action: RewindAction::Entity {
                entity_id: resolved_id,
                previous,
            },
        });
        Ok(())
    }

    /// Inserts or replaces an NPC belief record indexed by holder.
    pub fn add_belief(&mut self, belief: NpcBelief) {
        self.highest_turn_seq = self.highest_turn_seq.max(belief.source_turn_seq);
        let holder_key = normalize_entity_id(&belief.holder_id);
        let belief_id = belief.id.clone();
        self.beliefs_by_id.insert(belief_id.clone(), belief);
        push_unique(
            self.beliefs_by_holder.entry(holder_key).or_default(),
            &belief_id,
        );
    }

    fn invalidate_belief(&mut self, belief_id: &str) -> Result<(), MemoryError> {
        let Some(belief) = self.beliefs_by_id.get_mut(belief_id) else {
            return Err(MemoryError::BeliefNotFound(belief_id.to_owned()));
        };
        let previous_active = belief.active;
        belief.active = false;
        self.rewind_log.push(RewindEntry {
            turn_seq: self.highest_turn_seq,
            action: RewindAction::BeliefActive {
                belief_id: belief_id.to_owned(),
                previous_active,
            },
        });
        Ok(())
    }

    fn reveal_secret(
        &mut self,
        fact_id: &str,
        to_entity_ids: &[EntityId],
        turn: u32,
    ) -> Result<(), MemoryError> {
        let turn_seq = self.effective_turn_seq(u64::from(turn));
        let Some(fact) = self.facts_by_id.get_mut(fact_id) else {
            return Err(MemoryError::FactNotFound(fact_id.to_owned()));
        };
        self.rewind_log.push(RewindEntry {
            turn_seq,
            action: RewindAction::FactState {
                fact_id: fact.id.clone(),
                previous_status: fact.status,
                previous_valid_until_world_min: fact.valid_until_world_min,
                previous_superseded_by: fact.superseded_by.clone(),
                previous_visibility: fact.visibility.clone(),
                previous_witness_ids: fact.witness_ids.clone(),
            },
        });

        for recipient in to_entity_ids {
            if !recipient.trim().is_empty() && !contains_entity_id(&fact.witness_ids, recipient) {
                fact.witness_ids.push(recipient.clone());
            }
        }
        match &mut fact.visibility {
            FactVisibility::DmOnly => {
                if to_entity_ids.is_empty() {
                    fact.visibility = FactVisibility::Party;
                } else {
                    fact.visibility = FactVisibility::PrivateTo(to_entity_ids.to_vec());
                }
            }
            FactVisibility::PrivateTo(existing) => {
                for recipient in to_entity_ids {
                    if !recipient.trim().is_empty() && !contains_entity_id(existing, recipient) {
                        existing.push(recipient.clone());
                    }
                }
            }
            FactVisibility::WitnessedOnly | FactVisibility::Party | FactVisibility::Public => {}
        }
        Ok(())
    }

    /// Records or updates a world-history entry.
    pub fn record_history(&mut self, entry: WorldHistoryEntry) {
        let history_id = entry.id.clone();
        let previous = self.history_by_id.insert(history_id.clone(), entry);
        self.rewind_log.push(RewindEntry {
            turn_seq: self.highest_turn_seq,
            action: RewindAction::History {
                history_id,
                previous,
            },
        });
    }

    /// Records a room-scoped witnessed beat indexed by `place_id`.
    pub fn record_beat(&mut self, beat: WitnessedBeat) {
        self.highest_turn_seq = self.highest_turn_seq.max(beat.source_turn_seq);
        let place_key = normalize_entity_id(&beat.place_id);
        let beat_id = beat.id.clone();
        self.beats_by_id.insert(beat_id.clone(), beat);
        push_unique(self.beats_by_place.entry(place_key).or_default(), &beat_id);
    }

    /// Returns a canonical fact by exact id.
    #[must_use]
    pub fn fact(&self, id: &str) -> Option<&CanonicalFact> {
        self.facts_by_id.get(id)
    }

    /// Iterates over all stored canonical facts (active, superseded, and resolved).
    pub fn facts(&self) -> impl Iterator<Item = &CanonicalFact> {
        self.facts_by_id.values()
    }

    /// Returns all canonical facts that held at `world_min` (bi-temporal time-travel query).
    #[must_use]
    pub fn active_facts_at(&self, world_min: u64) -> Vec<&CanonicalFact> {
        let mut out: Vec<&CanonicalFact> = self
            .facts_by_id
            .values()
            .filter(|fact| fact.is_valid_at(world_min))
            .collect();
        out.sort_by(|left, right| {
            left.valid_from_world_min
                .cmp(&right.valid_from_world_min)
                .then_with(|| left.created_turn.cmp(&right.created_turn))
                .then_with(|| left.id.cmp(&right.id))
        });
        out
    }

    /// Returns all active beliefs held by `holder_id`, sorted deterministically.
    #[must_use]
    pub fn beliefs_for(&self, holder_id: &str) -> Vec<&NpcBelief> {
        let key = self
            .resolve_entity_id(holder_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(holder_id));
        let Some(ids) = self.beliefs_by_holder.get(&key) else {
            return Vec::new();
        };
        let mut out: Vec<&NpcBelief> = ids
            .iter()
            .filter_map(|id| self.beliefs_by_id.get(id))
            .filter(|belief| belief.active)
            .collect();
        out.sort_by(|left, right| {
            right
                .created_turn
                .cmp(&left.created_turn)
                .then_with(|| left.id.cmp(&right.id))
        });
        out
    }

    /// Returns all beats recorded in `place_id` in chronological order.
    #[must_use]
    pub fn beats_at_place(&self, place_id: &str) -> Vec<&WitnessedBeat> {
        let key = self
            .resolve_entity_id(place_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(place_id));
        let Some(ids) = self.beats_by_place.get(&key) else {
            return Vec::new();
        };
        let mut out: Vec<&WitnessedBeat> = ids
            .iter()
            .filter_map(|id| self.beats_by_id.get(id))
            .collect();
        out.sort_by(|left, right| {
            left.turn
                .cmp(&right.turn)
                .then_with(|| left.source_turn_seq.cmp(&right.source_turn_seq))
                .then_with(|| left.id.cmp(&right.id))
        });
        out
    }

    /// Returns all world-history entries sorted deterministically.
    #[must_use]
    pub fn history_entries(&self) -> Vec<&WorldHistoryEntry> {
        let mut out: Vec<&WorldHistoryEntry> = self.history_by_id.values().collect();
        out.sort_by(|left, right| {
            right
                .salience
                .cmp(&left.salience)
                .then_with(|| left.id.cmp(&right.id))
        });
        out
    }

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

    /// Returns entity ids whose active fact count exceeds their latest dossier by `>= threshold`.
    #[must_use]
    pub fn entities_needing_dossier(&self, threshold: u32) -> Vec<EntityId> {
        let mut candidates = Vec::new();
        for (entity_key, fact_ids) in &self.facts_by_entity {
            let active_count = fact_ids
                .iter()
                .filter_map(|id| self.facts_by_id.get(id))
                .filter(|fact| fact.is_active())
                .count();
            let active_u32 = u32::try_from(active_count).unwrap_or(u32::MAX);
            let covered = self
                .dossiers_by_entity
                .get(entity_key)
                .and_then(|list| list.iter().map(|d| d.covered_fact_count).max())
                .unwrap_or(0);
            if active_u32.saturating_sub(covered) >= threshold && active_u32 > 0 {
                let canonical = self
                    .resolve_entity_id(entity_key)
                    .map(str::to_owned)
                    .unwrap_or_else(|| entity_key.clone());
                candidates.push(canonical);
            }
        }
        candidates.sort();
        candidates.dedup();
        candidates
    }

    /// Computes the audience-scoped SHA-256 event-set hash over an entity's active visible facts.
    #[must_use]
    pub fn entity_event_set_hash(&self, entity_id: &str, audience: &MemoryAudience) -> String {
        let key = self
            .resolve_entity_id(entity_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(entity_id));
        let Some(fact_ids) = self.facts_by_entity.get(&key) else {
            return compute_digest_set_hash(&[]);
        };
        let digests: Vec<&str> = fact_ids
            .iter()
            .filter_map(|id| self.facts_by_id.get(id))
            .filter(|fact| fact.is_active() && audience.allows(fact))
            .map(|fact| fact.body_digest.as_str())
            .collect();
        compute_digest_set_hash(&digests)
    }

    /// Inserts or replaces an [`EntityDossier`] for its `(entity_id, audience_tier)` pair.
    pub fn upsert_dossier(&mut self, dossier: EntityDossier) {
        let entity_key = self
            .resolve_entity_id(&dossier.entity_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(&dossier.entity_id));
        let tier = dossier.audience_tier.clone();
        let entry = self
            .dossiers_by_entity
            .entry(entity_key.clone())
            .or_default();
        let previous = if let Some(slot) = entry.iter_mut().find(|item| item.audience_tier == tier)
        {
            Some(std::mem::replace(slot, dossier))
        } else {
            entry.push(dossier);
            None
        };
        self.rewind_log.push(RewindEntry {
            turn_seq: self.highest_turn_seq,
            action: RewindAction::Dossier {
                entity_id: entity_key,
                audience_tier: tier,
                previous,
            },
        });
    }

    /// Looks up a cached dossier for `(entity_id, audience_tier)`.
    #[must_use]
    pub fn dossier(&self, entity_id: &str, audience_tier: &str) -> Option<&EntityDossier> {
        let entity_key = self
            .resolve_entity_id(entity_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(entity_id));
        self.dossiers_by_entity
            .get(&entity_key)?
            .iter()
            .find(|dossier| dossier.audience_tier == audience_tier)
    }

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

    pub(crate) fn facts_for_entity_key(&self, entity_id: &str) -> Vec<&CanonicalFact> {
        let key = self
            .resolve_entity_id(entity_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(entity_id));
        self.facts_by_entity
            .get(&key)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| self.facts_by_id.get(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn facts_for_place_key(&self, place_id: &str) -> Vec<&CanonicalFact> {
        let key = self
            .resolve_entity_id(place_id)
            .map(normalize_entity_id)
            .unwrap_or_else(|| normalize_entity_id(place_id));
        self.facts_by_place
            .get(&key)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| self.facts_by_id.get(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn bm25_postings_for(&self, token: &str) -> Option<&[(FactId, u32)]> {
        self.bm25_postings.get(token).map(Vec::as_slice)
    }

    pub(crate) fn bm25_doc_length(&self, fact_id: &str) -> u32 {
        self.bm25_doc_lengths.get(fact_id).copied().unwrap_or(1)
    }

    fn effective_turn_seq(&mut self, hint: u64) -> u64 {
        let seq = if hint > 0 {
            hint
        } else {
            self.highest_turn_seq
        };
        self.highest_turn_seq = self.highest_turn_seq.max(seq);
        seq
    }

    fn allocate_fact_id(&mut self) -> FactId {
        loop {
            self.next_fact_seq = self.next_fact_seq.saturating_add(1);
            let candidate = format!("fact:{:08}", self.next_fact_seq);
            if !self.facts_by_id.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    fn insert_fact_indexed(&mut self, fact: CanonicalFact) {
        let id = fact.id.clone();
        if fact.is_active() {
            self.digest_to_fact_id
                .insert(fact.body_digest.clone(), id.clone());
        }
        push_unique(
            self.facts_by_entity
                .entry(normalize_entity_id(&fact.subject_id))
                .or_default(),
            &id,
        );
        for related in &fact.related_ids {
            push_unique(
                self.facts_by_entity
                    .entry(normalize_entity_id(related))
                    .or_default(),
                &id,
            );
        }
        if let Some(place_id) = &fact.place_id {
            push_unique(
                self.facts_by_place
                    .entry(normalize_entity_id(place_id))
                    .or_default(),
                &id,
            );
        }
        push_unique(self.facts_by_kind.entry(fact.kind).or_default(), &id);
        self.index_fact_bm25(&fact);
        self.facts_by_id.insert(id, fact);
    }

    fn index_fact_bm25(&mut self, fact: &CanonicalFact) {
        let tokens = fact_tokens(fact);
        let doc_len = u32::try_from(tokens.len()).unwrap_or(u32::MAX).max(1);
        self.bm25_doc_lengths.insert(fact.id.clone(), doc_len);

        let mut term_freqs: HashMap<String, u32> = HashMap::new();
        for token in tokens {
            *term_freqs.entry(token).or_insert(0) += 1;
        }
        for (token, count) in term_freqs {
            let postings = self.bm25_postings.entry(token).or_default();
            if let Some(existing) = postings.iter_mut().find(|(fid, _)| fid == &fact.id) {
                existing.1 = count;
            } else {
                postings.push((fact.id.clone(), count));
            }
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

    fn rebuild_alias_index(&mut self) {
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

    fn rebuild_all_indexes(&mut self) {
        self.rebuild_alias_index();
        self.digest_to_fact_id.clear();
        self.facts_by_entity.clear();
        self.facts_by_place.clear();
        self.facts_by_kind.clear();
        self.beliefs_by_holder.clear();
        self.beats_by_place.clear();
        self.bm25_postings.clear();
        self.bm25_doc_lengths.clear();

        let mut facts: Vec<CanonicalFact> = self.facts_by_id.values().cloned().collect();
        facts.sort_by(|left, right| left.id.cmp(&right.id));
        for fact in facts {
            let id = fact.id.clone();
            if fact.is_active() {
                self.digest_to_fact_id
                    .insert(fact.body_digest.clone(), id.clone());
            }
            push_unique(
                self.facts_by_entity
                    .entry(normalize_entity_id(&fact.subject_id))
                    .or_default(),
                &id,
            );
            for related in &fact.related_ids {
                push_unique(
                    self.facts_by_entity
                        .entry(normalize_entity_id(related))
                        .or_default(),
                    &id,
                );
            }
            if let Some(place_id) = &fact.place_id {
                push_unique(
                    self.facts_by_place
                        .entry(normalize_entity_id(place_id))
                        .or_default(),
                    &id,
                );
            }
            push_unique(self.facts_by_kind.entry(fact.kind).or_default(), &id);
            self.index_fact_bm25(&fact);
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

    fn to_snapshot(&self) -> GraphSnapshot {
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

    fn from_snapshot(snapshot: GraphSnapshot) -> Self {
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
        graph.rebuild_all_indexes();
        graph
    }
}

/// Tokenizes text into normalized lexical terms for BM25 indexing and query matching.
#[must_use]
pub(crate) fn tokenize_lexical(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in text.split(|ch: char| !ch.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        let lower = raw.to_lowercase();
        let is_digit_token = lower.chars().all(|ch| ch.is_ascii_digit());
        if !is_digit_token && (lower.len() < 2 || STOPWORDS.contains(&lower.as_str())) {
            continue;
        }
        tokens.push(lower);
    }
    tokens
}

fn fact_tokens(fact: &CanonicalFact) -> Vec<String> {
    let mut tokens = tokenize_lexical(&fact.text);
    tokens.extend(tokenize_lexical(&fact.subject_id));
    for related in &fact.related_ids {
        tokens.extend(tokenize_lexical(related));
    }
    if let Some(place_id) = &fact.place_id {
        tokens.extend(tokenize_lexical(place_id));
    }
    tokens
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|existing| existing == value) {
        list.push(value.to_owned());
    }
}
