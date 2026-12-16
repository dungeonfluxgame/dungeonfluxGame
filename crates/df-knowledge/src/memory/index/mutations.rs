//! Atomic graph mutations: entity upserts, emotion shifts, bi-temporal fact assertion and
//! supersession, belief/beat/history/dossier commits, and incremental secondary-index updates.

use super::super::store::MemoryError;
use super::super::types::{
    Attitude, CanonicalFact, EmotionalTone, EntityCard, EntityDossier, EntityId, EntityKind,
    EntityStatus, FactDelta, FactId, FactKind, FactStatus, FactVisibility, NewFact, NpcBelief,
    WitnessedBeat, WorldHistoryEntry, compute_fact_digest, contains_entity_id, normalize_entity_id,
};
use super::{
    InMemoryFactGraph, RewindAction, index_entity_aliases, index_fact_bm25_into, push_unique,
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

impl InMemoryFactGraph {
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
        let rebuild_aliases = match (&previous, self.entities_by_id.get(&id)) {
            (None, Some(current)) => {
                index_entity_aliases(&mut self.entity_aliases_to_id, current);
                false
            }
            (Some(prev), Some(current)) => {
                prev.display_name != current.display_name || prev.aliases != current.aliases
            }
            _ => false,
        };
        if rebuild_aliases {
            self.rebuild_alias_index();
        }
        self.push_rewind(
            turn_seq,
            RewindAction::Entity {
                entity_id: id,
                previous,
            },
        );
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
            let previous = {
                let Some(card) = self.entities_by_id.get_mut(&id) else {
                    continue;
                };
                let baseline = card
                    .backstory_profile
                    .as_ref()
                    .map_or(EmotionalTone::Calm, |profile| profile.baseline_mood);
                let mut candidate = card.emotional_state.clone();
                if !candidate.settle_toward_baseline(baseline, current_turn, decay_turns) {
                    continue;
                }
                let prev = Some(Box::new(card.clone()));
                card.emotional_state = candidate;
                card.updated_turn = current_turn;
                prev
            };
            self.push_rewind(
                turn_seq,
                RewindAction::Entity {
                    entity_id: id,
                    previous,
                },
            );
            settled_count += 1;
        }
        settled_count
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

        if let Some(existing_id) = self.digest_to_fact_id.get(&digest).cloned()
            && self
                .facts_by_id
                .get(&existing_id)
                .is_some_and(CanonicalFact::is_active)
        {
            let turn_seq = self.effective_turn_seq(new_fact.source_turn_seq);
            let mut merged_entities = Vec::new();
            let rewind_action = if let Some(existing) = self.facts_by_id.get_mut(&existing_id) {
                let previous_related_ids = existing.related_ids.clone();
                let previous_witness_ids = existing.witness_ids.clone();
                let previous_salience = existing.salience;
                let previous_had_embedding = existing.embedding.is_some();
                let mut changed = false;

                for rel in related_ids {
                    if !contains_entity_id(&existing.related_ids, &rel) {
                        existing.related_ids.push(rel.clone());
                        merged_entities.push(rel);
                        changed = true;
                    }
                }
                for witness in new_fact.witness_ids {
                    if !witness.trim().is_empty()
                        && !contains_entity_id(&existing.witness_ids, &witness)
                    {
                        existing.witness_ids.push(witness);
                        changed = true;
                    }
                }
                let clamped = new_fact.salience.clamp(1, 5);
                if clamped > existing.salience {
                    existing.salience = clamped;
                    changed = true;
                }
                if existing.embedding.is_none() && new_fact.embedding.is_some() {
                    existing.embedding = new_fact.embedding;
                    changed = true;
                }
                changed.then_some(RewindAction::FactMerge {
                    fact_id: existing_id.clone(),
                    previous_related_ids,
                    previous_witness_ids,
                    previous_salience,
                    previous_had_embedding,
                })
            } else {
                None
            };

            if let Some(action) = rewind_action {
                self.push_rewind(turn_seq, action);
            }
            if !merged_entities.is_empty() {
                for entity_id in merged_entities {
                    push_unique(
                        self.facts_by_entity
                            .entry(normalize_entity_id(&entity_id))
                            .or_default(),
                        &existing_id,
                    );
                }
                if let Some(fact) = self.facts_by_id.get(&existing_id) {
                    index_fact_bm25_into(
                        &mut self.bm25_postings,
                        &mut self.bm25_doc_lengths,
                        fact,
                    );
                }
            }
            return Ok(existing_id);
        }

        let id = match new_fact.id.filter(|value| !value.trim().is_empty()) {
            Some(explicit) => explicit,
            None => self.allocate_fact_id(),
        };
        self.highest_turn_seq = self.highest_turn_seq.max(new_fact.source_turn_seq);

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

        let rewind_action = self.facts_by_id.get_mut(old_fact_id).map(|old_fact| {
            let action = RewindAction::FactState {
                fact_id: old_fact.id.clone(),
                previous_status: old_fact.status,
                previous_valid_until_world_min: old_fact.valid_until_world_min,
                previous_superseded_by: old_fact.superseded_by.clone(),
                previous_visibility: old_fact.visibility.clone(),
                previous_witness_ids: old_fact.witness_ids.clone(),
            };
            old_fact.status = FactStatus::Superseded;
            old_fact.valid_until_world_min = Some(world_min);
            old_fact.superseded_by = Some(new_id.clone());
            action
        });
        if let Some(action) = rewind_action {
            self.push_rewind(turn_seq, action);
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
        let rewind_action = self.facts_by_id.get_mut(fact_id).map(|fact| {
            let action = RewindAction::FactState {
                fact_id: fact.id.clone(),
                previous_status: fact.status,
                previous_valid_until_world_min: fact.valid_until_world_min,
                previous_superseded_by: fact.superseded_by.clone(),
                previous_visibility: fact.visibility.clone(),
                previous_witness_ids: fact.witness_ids.clone(),
            };
            fact.status = FactStatus::Resolved;
            fact.valid_until_world_min = Some(world_min);
            if self
                .digest_to_fact_id
                .get(&fact.body_digest)
                .is_some_and(|mapped| mapped == fact_id)
            {
                self.digest_to_fact_id.remove(&fact.body_digest);
            }
            action
        });
        if let Some(action) = rewind_action {
            self.push_rewind(turn_seq, action);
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
        let previous = self.entities_by_id.get_mut(&resolved_id).map(|card| {
            let prev = Box::new(card.clone());
            card.location_id = Some(resolved_place);
            card.updated_turn = turn;
            prev
        });
        if previous.is_some() {
            self.push_rewind(
                turn_seq,
                RewindAction::Entity {
                    entity_id: resolved_id,
                    previous,
                },
            );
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
        let (display_name, location_id, previous) = match self.entities_by_id.get_mut(&resolved_id)
        {
            Some(card) => {
                let prev = Some(Box::new(card.clone()));
                card.status = status;
                card.updated_turn = turn;
                (card.display_name.clone(), card.location_id.clone(), prev)
            }
            None => return Err(MemoryError::EntityNotFound(entity_id.to_owned())),
        };
        self.push_rewind(
            turn_seq,
            RewindAction::Entity {
                entity_id: resolved_id.clone(),
                previous,
            },
        );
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
        let previous = {
            let Some(card) = self.entities_by_id.get_mut(&resolved_id) else {
                return Err(MemoryError::EntityNotFound(resolved_id));
            };
            let prev = Some(Box::new(card.clone()));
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
            prev
        };
        self.push_rewind(
            turn_seq,
            RewindAction::Entity {
                entity_id: resolved_id,
                previous,
            },
        );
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
        let previous_active = {
            let Some(belief) = self.beliefs_by_id.get_mut(belief_id) else {
                return Err(MemoryError::BeliefNotFound(belief_id.to_owned()));
            };
            let prev = belief.active;
            belief.active = false;
            prev
        };
        self.push_rewind(
            self.highest_turn_seq,
            RewindAction::BeliefActive {
                belief_id: belief_id.to_owned(),
                previous_active,
            },
        );
        Ok(())
    }

    fn reveal_secret(
        &mut self,
        fact_id: &str,
        to_entity_ids: &[EntityId],
        turn: u32,
    ) -> Result<(), MemoryError> {
        let turn_seq = self.effective_turn_seq(u64::from(turn));
        let action = {
            let Some(fact) = self.facts_by_id.get_mut(fact_id) else {
                return Err(MemoryError::FactNotFound(fact_id.to_owned()));
            };
            let rewind_action = RewindAction::FactState {
                fact_id: fact.id.clone(),
                previous_status: fact.status,
                previous_valid_until_world_min: fact.valid_until_world_min,
                previous_superseded_by: fact.superseded_by.clone(),
                previous_visibility: fact.visibility.clone(),
                previous_witness_ids: fact.witness_ids.clone(),
            };

            for recipient in to_entity_ids {
                if !recipient.trim().is_empty() && !contains_entity_id(&fact.witness_ids, recipient)
                {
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
                        if !recipient.trim().is_empty() && !contains_entity_id(existing, recipient)
                        {
                            existing.push(recipient.clone());
                        }
                    }
                }
                FactVisibility::WitnessedOnly | FactVisibility::Party | FactVisibility::Public => {}
            }
            rewind_action
        };
        self.push_rewind(turn_seq, action);
        Ok(())
    }

    /// Records or updates a world-history entry.
    pub fn record_history(&mut self, entry: WorldHistoryEntry) {
        let history_id = entry.id.clone();
        let previous = self.history_by_id.insert(history_id.clone(), entry);
        self.push_rewind(
            self.highest_turn_seq,
            RewindAction::History {
                history_id,
                previous,
            },
        );
    }

    /// Records a room-scoped witnessed beat indexed by `place_id`.
    pub fn record_beat(&mut self, beat: WitnessedBeat) {
        self.highest_turn_seq = self.highest_turn_seq.max(beat.source_turn_seq);
        let place_key = normalize_entity_id(&beat.place_id);
        let beat_id = beat.id.clone();
        self.beats_by_id.insert(beat_id.clone(), beat);
        push_unique(self.beats_by_place.entry(place_key).or_default(), &beat_id);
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
        self.push_rewind(
            self.highest_turn_seq,
            RewindAction::Dossier {
                entity_id: entity_key,
                audience_tier: tier,
                previous,
            },
        );
    }

    fn effective_turn_seq(&mut self, hint: u64) -> u64 {
        let seq = self.highest_turn_seq.max(hint);
        self.highest_turn_seq = seq;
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
        index_fact_bm25_into(&mut self.bm25_postings, &mut self.bm25_doc_lengths, &fact);
        self.facts_by_id.insert(id, fact);
    }
}
