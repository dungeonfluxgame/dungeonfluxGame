//! In-memory bi-temporal fact graph with fast rebuilt secondary and BM25 lexical indexes.
//!
//! All state serializes cleanly to JSON via a compact snapshot representation and deterministically
//! rebuilds every secondary index on load or rewind.

mod mutations;
mod rewind;
mod snapshot;

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde::{Deserialize, Serialize};

use super::types::{
    CanonicalFact, EntityCard, EntityDossier, EntityId, FactId, FactKind, FactStatus,
    FactVisibility, MemoryAudience, NpcBelief, WitnessedBeat, WorldHistoryEntry,
    compute_digest_set_hash, normalize_entity_id,
};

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
    FactMerge {
        fact_id: FactId,
        previous_related_ids: Vec<EntityId>,
        previous_witness_ids: Vec<EntityId>,
        previous_salience: u8,
        #[serde(default)]
        previous_had_embedding: bool,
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

    /// Returns a canonical fact by exact id.
    #[must_use]
    pub fn fact(&self, id: &str) -> Option<&CanonicalFact> {
        self.facts_by_id.get(id)
    }

    /// Iterates over all stored canonical facts (active, superseded, and resolved).
    pub fn facts(&self) -> impl Iterator<Item = &CanonicalFact> {
        self.facts_by_id.values()
    }

    /// Returns all canonical facts referencing `entity_id` as subject or related entity.
    #[must_use]
    pub fn facts_for_entity(&self, entity_id: &str) -> Vec<&CanonicalFact> {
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

    /// Returns all canonical facts located at `place_id`.
    #[must_use]
    pub fn facts_for_place(&self, place_id: &str) -> Vec<&CanonicalFact> {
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

    pub(crate) fn bm25_postings_for(&self, token: &str) -> Option<&[(FactId, u32)]> {
        self.bm25_postings.get(token).map(Vec::as_slice)
    }

    pub(crate) fn bm25_doc_length(&self, fact_id: &str) -> u32 {
        self.bm25_doc_lengths.get(fact_id).copied().unwrap_or(1)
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

fn index_fact_bm25_into(
    bm25_postings: &mut HashMap<String, Vec<(FactId, u32)>>,
    bm25_doc_lengths: &mut HashMap<FactId, u32>,
    fact: &CanonicalFact,
) {
    let tokens = fact_tokens(fact);
    let doc_len = u32::try_from(tokens.len()).unwrap_or(u32::MAX).max(1);
    bm25_doc_lengths.insert(fact.id.clone(), doc_len);

    let mut term_freqs: HashMap<String, u32> = HashMap::new();
    for token in tokens {
        *term_freqs.entry(token).or_insert(0) += 1;
    }
    for (token, count) in term_freqs {
        let postings = bm25_postings.entry(token).or_default();
        if let Some(existing) = postings.iter_mut().find(|(fid, _)| fid == &fact.id) {
            existing.1 = count;
        } else {
            postings.push((fact.id.clone(), count));
        }
    }
}

fn index_entity_aliases(entity_aliases_to_id: &mut HashMap<String, EntityId>, card: &EntityCard) {
    let id_key = normalize_entity_id(&card.id);
    if !id_key.is_empty() {
        entity_aliases_to_id.insert(id_key, card.id.clone());
    }
    let name_key = normalize_entity_id(&card.display_name);
    if !name_key.is_empty() {
        insert_alias_deterministic(entity_aliases_to_id, name_key, &card.id);
    }
    for alias in &card.aliases {
        let alias_key = normalize_entity_id(alias);
        if !alias_key.is_empty() {
            insert_alias_deterministic(entity_aliases_to_id, alias_key, &card.id);
        }
    }
}

fn insert_alias_deterministic(
    entity_aliases_to_id: &mut HashMap<String, EntityId>,
    key: String,
    card_id: &str,
) {
    match entity_aliases_to_id.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(card_id.to_owned());
        }
        Entry::Occupied(mut slot) => {
            if card_id < slot.get().as_str() && normalize_entity_id(slot.get()) != *slot.key() {
                *slot.get_mut() = card_id.to_owned();
            }
        }
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|existing| existing == value) {
        list.push(value.to_owned());
    }
}
