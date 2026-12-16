//! Strict audience-before-ranking tiered context retrieval with hybrid BM25 + vector RRF.
//!
//! Unauthorized records are excluded before any document-frequency statistics, graph expansion,
//! scoring, or budget accounting occur, guaranteeing non-interference between hidden truths and
//! observable outputs.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::config::MemoryEngineConfig;
use super::index::{InMemoryFactGraph, tokenize_lexical};
use super::types::{
    CanonicalFact, EntityCard, EntityDossier, EntityId, FactKind, MemoryAudience, NpcBelief,
    WitnessedBeat, WorldHistoryEntry, normalize_entity_id,
};

const RRF_K: f32 = 60.0;
const BM25_K1: f32 = 1.5;
const BM25_B: f32 = 0.75;
const RECENCY_HALF_LIFE_TURNS: f32 = 25.0;

impl MemoryAudience {
    /// Returns the ordered dossier audience tier keys this observer is permitted to read,
    /// from most specific to most general.
    #[must_use]
    pub fn allowed_dossier_tiers(&self) -> Vec<String> {
        match self {
            Self::Dm => vec![
                Self::Dm.dossier_tier(),
                Self::Party.dossier_tier(),
                Self::Public.dossier_tier(),
            ],
            Self::Public => vec![Self::Public.dossier_tier()],
            Self::Party | Self::Member(_) => {
                vec![Self::Party.dossier_tier(), Self::Public.dossier_tier()]
            }
            Self::Npc(_) => vec![self.dossier_tier(), Self::Public.dossier_tier()],
        }
    }
}

/// Retrieval tier that admitted a fact into a [`ContextPack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalTier {
    Pinned,
    Local,
    ColdRecall,
}

/// Audience-scoped query parameters for building a bounded prompt [`ContextPack`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalQuery {
    pub audience: MemoryAudience,
    pub query_text: String,
    #[serde(default)]
    pub query_embedding: Option<Vec<f32>>,
    #[serde(default)]
    pub current_place_id: Option<EntityId>,
    #[serde(default)]
    pub present_entity_ids: Vec<EntityId>,
    #[serde(default)]
    pub focus_entity_ids: Vec<EntityId>,
    #[serde(default)]
    pub current_turn: u32,
    #[serde(default)]
    pub current_world_min: Option<u64>,
}

/// One recalled historical fact paired with its deterministic hybrid relevance score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoredFact {
    pub fact: CanonicalFact,
    pub score: f32,
    pub tier: RetrievalTier,
}

/// Deterministic, character-budgeted context assembled for a single director or NPC call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPack {
    pub audience: MemoryAudience,
    pub pinned_facts: Vec<CanonicalFact>,
    pub history_callbacks: Vec<WorldHistoryEntry>,
    pub present_entities: Vec<EntityCard>,
    pub related_entities: Vec<EntityCard>,
    pub entity_dossiers: Vec<EntityDossier>,
    pub room_facts: Vec<CanonicalFact>,
    pub room_beats: Vec<WitnessedBeat>,
    pub npc_beliefs: Vec<NpcBelief>,
    pub recalled_facts: Vec<ScoredFact>,
    pub total_chars: usize,
    pub truncated_count: usize,
}

struct CharBudget {
    remaining: usize,
    used: usize,
    truncated: usize,
}

impl CharBudget {
    const fn new(max_chars: usize) -> Self {
        Self {
            remaining: max_chars,
            used: 0,
            truncated: 0,
        }
    }

    fn try_take(&mut self, cost: usize) -> bool {
        if cost <= self.remaining {
            self.remaining -= cost;
            self.used += cost;
            true
        } else {
            self.truncated += 1;
            false
        }
    }
}

/// Builds a bounded, audience-isolated [`ContextPack`] across Tier 0, Tier 1, and Tier 2.
#[must_use]
pub fn retrieve_context(
    graph: &InMemoryFactGraph,
    query: &RetrievalQuery,
    config: &MemoryEngineConfig,
) -> ContextPack {
    let cfg = config.clone().sanitized();
    let mut budget = CharBudget::new(cfg.max_context_chars);

    let fact_limit = match query.audience {
        MemoryAudience::Npc(_) => cfg.max_npc_facts,
        _ => cfg.max_prompt_facts,
    };

    let current_place_norm = query
        .current_place_id
        .as_deref()
        .map(|place| resolve_norm(graph, place));

    let query_tokens: Vec<String> = dedup_tokens(tokenize_lexical(&query.query_text));
    let query_token_set: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();

    // Strict audience-before-ranking gate: collect all permitted temporally valid facts once.
    let mut permitted_facts: HashMap<&str, &CanonicalFact> = HashMap::new();
    let mut visible_total_tokens: u64 = 0;
    for fact in graph.facts() {
        if is_fact_eligible(fact, query) {
            permitted_facts.insert(fact.id.as_str(), fact);
            visible_total_tokens += u64::from(graph.bm25_doc_length(&fact.id));
        }
    }

    let (present_entities, present_norm_set, present_faction_norms) =
        collect_present_entities(graph, query, current_place_norm.as_deref(), &mut budget);

    let mut focus_norm_set: HashSet<String> = present_norm_set.clone();
    for entity_id in &query.focus_entity_ids {
        let norm = resolve_norm(graph, entity_id);
        if !norm.is_empty() {
            focus_norm_set.insert(norm);
        }
    }
    if let Some(place_norm) = &current_place_norm {
        focus_norm_set.insert(place_norm.clone());
    }

    let mut used_fact_ids: HashSet<&str> = HashSet::new();

    // Tier 0: Pinned high-salience facts, open Promises/Leads, and relevant WorldHistory callbacks.
    let pinned_cap = (fact_limit / 2).max(1).min(fact_limit);
    let pinned_facts = select_pinned_facts(
        &permitted_facts,
        &query_token_set,
        &focus_norm_set,
        current_place_norm.as_deref(),
        pinned_cap,
        &mut used_fact_ids,
        &mut budget,
    );

    let history_callbacks = select_history_callbacks(
        graph,
        query,
        current_place_norm.as_deref(),
        &present_faction_norms,
        &query_token_set,
        cfg.max_history_facts,
        &mut budget,
    );

    // Tier 1: 1-hop related entities (via permitted facts), dossiers, room facts, beats, beliefs.
    let related_entities = collect_related_entities(
        graph,
        &present_entities,
        &present_norm_set,
        &focus_norm_set,
        &permitted_facts,
        &mut budget,
    );

    let entity_dossiers = collect_dossiers(
        graph,
        &query.audience,
        &present_entities,
        &query.focus_entity_ids,
        &mut budget,
    );

    let remaining_fact_slots = fact_limit.saturating_sub(pinned_facts.len());
    let reserved_cold_slots = if remaining_fact_slots > 1 {
        (fact_limit / 3).max(1).min(remaining_fact_slots)
    } else {
        0
    };
    let local_cap = remaining_fact_slots.saturating_sub(reserved_cold_slots);

    let room_facts = select_room_facts(
        graph,
        current_place_norm.as_deref(),
        &present_norm_set,
        &permitted_facts,
        local_cap,
        &mut used_fact_ids,
        &mut budget,
    );

    let room_beats = select_room_beats(
        graph,
        query,
        current_place_norm.as_deref(),
        cfg.max_room_beats,
        &mut budget,
    );

    let npc_beliefs = select_npc_beliefs(graph, &query.audience, &present_entities, &mut budget);

    // Tier 2: Hybrid RRF recall across all remaining permitted facts from Turn 0..N.
    let cold_cap = fact_limit.saturating_sub(pinned_facts.len() + room_facts.len());
    let cold_ctx = ColdRecallContext {
        graph,
        query,
        cfg: &cfg,
        permitted_facts: &permitted_facts,
        visible_total_tokens,
        query_tokens: &query_tokens,
        focus_norms: &focus_norm_set,
        limit: cold_cap,
        used_fact_ids: &used_fact_ids,
    };
    let recalled_facts = select_cold_recall(&cold_ctx, &mut budget);

    ContextPack {
        audience: query.audience.clone(),
        pinned_facts,
        history_callbacks,
        present_entities,
        related_entities,
        entity_dossiers,
        room_facts,
        room_beats,
        npc_beliefs,
        recalled_facts,
        total_chars: budget.used,
        truncated_count: budget.truncated,
    }
}

fn is_fact_eligible(fact: &CanonicalFact, query: &RetrievalQuery) -> bool {
    if !query.audience.allows(fact) {
        return false;
    }
    match query.current_world_min {
        Some(world_min) => fact.is_valid_at(world_min),
        None => fact.is_active(),
    }
}

fn resolve_norm(graph: &InMemoryFactGraph, raw: &str) -> String {
    graph
        .resolve_entity_id(raw)
        .map(normalize_entity_id)
        .unwrap_or_else(|| normalize_entity_id(raw))
}

fn dedup_tokens(tokens: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(tokens.len());
    for token in tokens {
        if seen.insert(token.clone()) {
            out.push(token);
        }
    }
    out
}

fn collect_present_entities(
    graph: &InMemoryFactGraph,
    query: &RetrievalQuery,
    current_place_norm: Option<&str>,
    budget: &mut CharBudget,
) -> (Vec<EntityCard>, HashSet<String>, HashSet<String>) {
    let mut seen = HashSet::new();
    let mut candidates: Vec<&EntityCard> = Vec::new();

    for raw_id in &query.present_entity_ids {
        if let Some(card) = graph.entity(raw_id) {
            let norm = normalize_entity_id(&card.id);
            if seen.insert(norm) {
                candidates.push(card);
            }
        }
    }
    if let Some(place_norm) = current_place_norm {
        for card in graph.entities_at_place(place_norm) {
            let norm = normalize_entity_id(&card.id);
            if seen.insert(norm) {
                candidates.push(card);
            }
        }
    }
    candidates.sort_by(|left, right| left.id.cmp(&right.id));

    let mut present = Vec::new();
    let mut present_norms = HashSet::new();
    let mut faction_norms = HashSet::new();
    for card in candidates {
        let cost = estimate_entity_chars(card);
        if !budget.try_take(cost) {
            continue;
        }
        present_norms.insert(normalize_entity_id(&card.id));
        if let Some(faction_id) = &card.faction_id {
            faction_norms.insert(resolve_norm(graph, faction_id));
        }
        present.push(card.clone());
    }

    // Preserve explicit query present IDs even if no EntityCard exists yet.
    for raw_id in &query.present_entity_ids {
        let norm = resolve_norm(graph, raw_id);
        if !norm.is_empty() {
            present_norms.insert(norm);
        }
    }

    (present, present_norms, faction_norms)
}

fn select_pinned_facts<'a>(
    permitted_facts: &HashMap<&'a str, &'a CanonicalFact>,
    query_tokens: &HashSet<&str>,
    focus_norms: &HashSet<String>,
    current_place_norm: Option<&str>,
    limit: usize,
    used_fact_ids: &mut HashSet<&'a str>,
    budget: &mut CharBudget,
) -> Vec<CanonicalFact> {
    let mut candidates: Vec<(&'a CanonicalFact, u8, f32)> = permitted_facts
        .values()
        .filter(|fact| {
            fact.salience >= 4 || matches!(fact.kind, FactKind::Promise | FactKind::Lead)
        })
        .map(|fact| {
            let priority = u8::from(matches!(fact.kind, FactKind::Promise | FactKind::Lead));
            let affinity = quick_affinity(fact, query_tokens, focus_norms, current_place_norm);
            (*fact, priority, affinity)
        })
        .collect();

    candidates.sort_by(|left, right| {
        right
            .1
            .cmp(&left.1)
            .then_with(|| right.0.salience.cmp(&left.0.salience))
            .then_with(|| right.2.total_cmp(&left.2))
            .then_with(|| right.0.created_turn.cmp(&left.0.created_turn))
            .then_with(|| left.0.id.cmp(&right.0.id))
    });

    let mut out = Vec::new();
    for (fact, _, _) in candidates {
        if out.len() >= limit {
            budget.truncated += 1;
            continue;
        }
        let cost = estimate_fact_chars(fact);
        if !budget.try_take(cost) {
            continue;
        }
        used_fact_ids.insert(fact.id.as_str());
        out.push(fact.clone());
    }
    out
}

fn select_history_callbacks<'q>(
    graph: &InMemoryFactGraph,
    query: &RetrievalQuery,
    current_place_norm: Option<&str>,
    present_faction_norms: &HashSet<String>,
    query_tokens: &HashSet<&'q str>,
    limit: usize,
    budget: &mut CharBudget,
) -> Vec<WorldHistoryEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let max_token_matches = query_tokens.len().min(4);
    let mut scored: Vec<(&WorldHistoryEntry, f32)> = Vec::new();
    for entry in graph.history_entries() {
        if !query.audience.allows_history(entry) {
            continue;
        }
        let mut relevance = 0.0_f32;
        if let Some(place_norm) = current_place_norm
            && entry
                .affected_place_ids
                .iter()
                .any(|place| resolve_norm(graph, place) == place_norm)
        {
            relevance += 4.0;
        }
        if entry
            .affected_faction_ids
            .iter()
            .any(|faction| present_faction_norms.contains(&resolve_norm(graph, faction)))
        {
            relevance += 3.0;
        }
        if max_token_matches > 0 {
            let mut matched: [&'q str; 4] = [""; 4];
            let mut match_count = 0_usize;
            let fields = [
                entry.title.as_str(),
                entry.summary.as_str(),
                entry.era.as_str(),
            ];
            for text in fields
                .into_iter()
                .chain(entry.lingering_effects.iter().map(String::as_str))
                .chain(entry.hooks_into_present.iter().map(String::as_str))
            {
                if match_count >= max_token_matches {
                    break;
                }
                for_each_lexical_token(text, |token| {
                    if let Some(&qtok) = query_tokens.get(token)
                        && !matched[..match_count].contains(&qtok)
                    {
                        matched[match_count] = qtok;
                        match_count += 1;
                        if match_count >= max_token_matches {
                            return false;
                        }
                    }
                    true
                });
            }
            if match_count > 0 {
                relevance += (match_count as f32).min(4.0) * 1.5;
            }
        }
        if relevance > 0.0 || entry.salience >= 5 {
            let total = relevance + f32::from(entry.salience.clamp(1, 5)) * 0.2;
            scored.push((entry, total));
        }
    }

    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| right.0.salience.cmp(&left.0.salience))
            .then_with(|| left.0.id.cmp(&right.0.id))
    });

    let mut out = Vec::new();
    for (entry, _) in scored {
        if out.len() >= limit {
            budget.truncated += 1;
            continue;
        }
        let cost = estimate_history_chars(entry);
        if !budget.try_take(cost) {
            continue;
        }
        out.push(entry.clone());
    }
    out
}

fn collect_related_entities(
    graph: &InMemoryFactGraph,
    present_entities: &[EntityCard],
    present_norms: &HashSet<String>,
    focus_norms: &HashSet<String>,
    permitted_facts: &HashMap<&str, &CanonicalFact>,
    budget: &mut CharBudget,
) -> Vec<EntityCard> {
    let mut neighbor_ids: HashSet<String> = HashSet::new();
    for card in present_entities {
        if let Some(faction_id) = &card.faction_id {
            neighbor_ids.insert(resolve_norm(graph, faction_id));
        }
    }
    for entity_norm in focus_norms {
        for fact in graph.facts_for_entity(entity_norm) {
            if !permitted_facts.contains_key(fact.id.as_str()) {
                continue;
            }
            neighbor_ids.insert(resolve_norm(graph, &fact.subject_id));
            for rel in &fact.related_ids {
                neighbor_ids.insert(resolve_norm(graph, rel));
            }
        }
    }

    let mut cards: Vec<&EntityCard> = neighbor_ids
        .into_iter()
        .filter(|norm| !present_norms.contains(norm))
        .filter_map(|norm| graph.entity(&norm))
        .collect();
    cards.sort_by(|left, right| left.id.cmp(&right.id));
    cards.dedup_by(|left, right| left.id == right.id);

    let mut out = Vec::new();
    for card in cards {
        let cost = estimate_entity_chars(card);
        if !budget.try_take(cost) {
            continue;
        }
        out.push(card.clone());
    }
    out
}

fn collect_dossiers(
    graph: &InMemoryFactGraph,
    audience: &MemoryAudience,
    present_entities: &[EntityCard],
    focus_entity_ids: &[EntityId],
    budget: &mut CharBudget,
) -> Vec<EntityDossier> {
    let mut entity_ids: Vec<String> = present_entities.iter().map(|c| c.id.clone()).collect();
    for focus in focus_entity_ids {
        if let Some(resolved) = graph.resolve_entity_id(focus) {
            entity_ids.push(resolved.to_owned());
        } else if !focus.trim().is_empty() {
            entity_ids.push(focus.clone());
        }
    }
    entity_ids.sort();
    entity_ids.dedup();

    let allowed_tiers = audience.allowed_dossier_tiers();

    let mut out = Vec::new();
    for entity_id in entity_ids {
        let chosen = allowed_tiers
            .iter()
            .find_map(|tier| graph.dossier(&entity_id, tier));
        let Some(dossier) = chosen else {
            continue;
        };
        let cost = dossier.summary.len() + dossier.entity_id.len() + 24;
        if !budget.try_take(cost) {
            continue;
        }
        out.push(dossier.clone());
    }
    out
}

fn select_room_facts<'a>(
    graph: &InMemoryFactGraph,
    current_place_norm: Option<&str>,
    present_norms: &HashSet<String>,
    permitted_facts: &HashMap<&'a str, &'a CanonicalFact>,
    limit: usize,
    used_fact_ids: &mut HashSet<&'a str>,
    budget: &mut CharBudget,
) -> Vec<CanonicalFact> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen: HashSet<&'a str> = HashSet::new();
    let mut candidates: Vec<(&'a CanonicalFact, u8)> = Vec::new();

    if let Some(place_norm) = current_place_norm {
        for fact in graph.facts_for_place(place_norm) {
            if let Some(eligible) = permitted_facts.get(fact.id.as_str())
                && !used_fact_ids.contains(eligible.id.as_str())
                && seen.insert(eligible.id.as_str())
            {
                let priority = match eligible.kind {
                    FactKind::RoomFeature | FactKind::TradeOrPrice => 2,
                    _ => 1,
                };
                candidates.push((*eligible, priority));
            }
        }
    }

    for entity_norm in present_norms {
        for fact in graph.facts_for_entity(entity_norm) {
            if let Some(eligible) = permitted_facts.get(fact.id.as_str())
                && !used_fact_ids.contains(eligible.id.as_str())
                && seen.insert(eligible.id.as_str())
            {
                let priority = u8::from(matches!(
                    eligible.kind,
                    FactKind::Condition | FactKind::TradeOrPrice | FactKind::Relationship
                ));
                candidates.push((*eligible, priority));
            }
        }
    }

    candidates.sort_by(|left, right| {
        right
            .1
            .cmp(&left.1)
            .then_with(|| right.0.salience.cmp(&left.0.salience))
            .then_with(|| right.0.created_turn.cmp(&left.0.created_turn))
            .then_with(|| left.0.id.cmp(&right.0.id))
    });

    let mut out = Vec::new();
    for (fact, _) in candidates {
        if out.len() >= limit {
            budget.truncated += 1;
            continue;
        }
        let cost = estimate_fact_chars(fact);
        if !budget.try_take(cost) {
            continue;
        }
        used_fact_ids.insert(fact.id.as_str());
        out.push(fact.clone());
    }
    out
}

fn select_room_beats(
    graph: &InMemoryFactGraph,
    query: &RetrievalQuery,
    current_place_norm: Option<&str>,
    limit: usize,
    budget: &mut CharBudget,
) -> Vec<WitnessedBeat> {
    let Some(place_norm) = current_place_norm else {
        return Vec::new();
    };
    if limit == 0 {
        return Vec::new();
    }
    let visible: Vec<&WitnessedBeat> = graph
        .beats_at_place(place_norm)
        .into_iter()
        .filter(|beat| query.audience.allows_beat(beat))
        .collect();

    let start = visible.len().saturating_sub(limit);
    let mut selected_rev = Vec::new();
    for beat in visible[start..].iter().rev() {
        let cost = beat.speaker_name.len() + beat.text.len() + 16;
        if budget.try_take(cost) {
            selected_rev.push((*beat).clone());
        }
    }
    selected_rev.reverse();
    selected_rev
}

fn select_npc_beliefs(
    graph: &InMemoryFactGraph,
    audience: &MemoryAudience,
    present_entities: &[EntityCard],
    budget: &mut CharBudget,
) -> Vec<NpcBelief> {
    let mut beliefs: Vec<&NpcBelief> = match audience {
        MemoryAudience::Npc(npc_id) => graph.beliefs_for(npc_id),
        MemoryAudience::Dm => {
            let mut all = Vec::new();
            for entity in present_entities {
                all.extend(graph.beliefs_for(&entity.id));
            }
            all.sort_by(|left, right| {
                right
                    .created_turn
                    .cmp(&left.created_turn)
                    .then_with(|| left.id.cmp(&right.id))
            });
            all.dedup_by(|left, right| left.id == right.id);
            all
        }
        MemoryAudience::Public | MemoryAudience::Party | MemoryAudience::Member(_) => Vec::new(),
    };

    let mut out = Vec::new();
    for belief in beliefs.drain(..) {
        let cost = belief.claim.len() + belief.holder_id.len() + 20;
        if !budget.try_take(cost) {
            continue;
        }
        out.push(belief.clone());
    }
    out
}

struct ColdRecallContext<'a> {
    graph: &'a InMemoryFactGraph,
    query: &'a RetrievalQuery,
    cfg: &'a MemoryEngineConfig,
    permitted_facts: &'a HashMap<&'a str, &'a CanonicalFact>,
    visible_total_tokens: u64,
    query_tokens: &'a [String],
    focus_norms: &'a HashSet<String>,
    limit: usize,
    used_fact_ids: &'a HashSet<&'a str>,
}

fn select_cold_recall<'a>(ctx: &ColdRecallContext<'a>, budget: &mut CharBudget) -> Vec<ScoredFact> {
    if ctx.limit == 0 || ctx.permitted_facts.is_empty() {
        return Vec::new();
    }

    let n_visible = ctx.permitted_facts.len() as f32;
    let avgdl_visible = ((ctx.visible_total_tokens as f32) / n_visible).max(1.0);

    // 1. Compute BM25 scores strictly over audience-permitted facts.
    let mut bm25_scores: HashMap<&'a str, f32> = HashMap::new();
    for token in ctx.query_tokens {
        let Some(postings) = ctx.graph.bm25_postings_for(token) else {
            continue;
        };
        let mut visible_postings: Vec<(&'a str, u32)> = Vec::new();
        for (fact_id, tf) in postings {
            if let Some(fact) = ctx.permitted_facts.get(fact_id.as_str()) {
                visible_postings.push((fact.id.as_str(), *tf));
            }
        }
        let df = visible_postings.len() as f32;
        if df == 0.0 {
            continue;
        }
        let idf = ((n_visible - df + 0.5) / (df + 0.5) + 1.0).ln();
        for (fact_id, tf) in visible_postings {
            if ctx.used_fact_ids.contains(fact_id) {
                continue;
            }
            let dl = ctx.graph.bm25_doc_length(fact_id) as f32;
            let tf_f = tf as f32;
            let denom = tf_f + BM25_K1 * (1.0 - BM25_B + BM25_B * (dl / avgdl_visible));
            let score = idf * ((tf_f * (BM25_K1 + 1.0)) / denom.max(f32::EPSILON));
            *bm25_scores.entry(fact_id).or_insert(0.0) += score;
        }
    }

    let lex_ranks = compute_ranks(&bm25_scores);

    // 2. Compute cosine vector scores strictly over audience-permitted facts when enabled.
    let mut vec_scores: HashMap<&'a str, f32> = HashMap::new();
    if ctx.cfg.embeddings_enabled
        && let Some(query_vec) = ctx.query.query_embedding.as_deref()
        && !query_vec.is_empty()
    {
        for (&fact_id, fact) in ctx.permitted_facts {
            if ctx.used_fact_ids.contains(fact_id) {
                continue;
            }
            let Some(fact_vec) = fact.embedding.as_deref() else {
                continue;
            };
            if let Some(cos) = cosine_similarity(query_vec, fact_vec)
                && cos > 0.0
            {
                vec_scores.insert(fact_id, cos);
            }
        }
    }
    let vec_ranks = compute_ranks(&vec_scores);

    // 3. Fuse RRF(lex, vec) + entity overlap + salience + recency decay across remaining facts.
    let mut scored: Vec<(&'a CanonicalFact, f32)> = Vec::new();
    for (&fact_id, &fact) in ctx.permitted_facts {
        if ctx.used_fact_ids.contains(fact_id) {
            continue;
        }
        let rrf_lex = lex_ranks
            .get(fact_id)
            .map_or(0.0, |rank| (RRF_K + 1.0) / (RRF_K + *rank as f32));
        let rrf_vec = vec_ranks
            .get(fact_id)
            .map_or(0.0, |rank| (RRF_K + 1.0) / (RRF_K + *rank as f32));
        let overlap = entity_overlap_score(fact, ctx.focus_norms);
        let salience = f32::from(fact.salience.clamp(1, 5)) / 5.0;
        let age_turns = ctx.query.current_turn.saturating_sub(fact.created_turn) as f32;
        let recency = 1.0 / (1.0 + age_turns / RECENCY_HALF_LIFE_TURNS);

        let total = ctx.cfg.bm25_weight * rrf_lex
            + ctx.cfg.vector_weight * rrf_vec
            + ctx.cfg.entity_weight * overlap
            + ctx.cfg.salience_weight * salience
            + ctx.cfg.recency_weight * recency;

        scored.push((fact, total));
    }

    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| right.0.created_turn.cmp(&left.0.created_turn))
            .then_with(|| left.0.id.cmp(&right.0.id))
    });

    let mut out = Vec::new();
    for (fact, score) in scored {
        if out.len() >= ctx.limit {
            budget.truncated += 1;
            continue;
        }
        let cost = estimate_fact_chars(fact);
        if !budget.try_take(cost) {
            continue;
        }
        out.push(ScoredFact {
            fact: fact.clone(),
            score,
            tier: RetrievalTier::ColdRecall,
        });
    }
    out
}

fn compute_ranks<'a>(scores: &HashMap<&'a str, f32>) -> HashMap<&'a str, usize> {
    let mut ranked: Vec<(&'a str, f32)> = scores
        .iter()
        .filter(|(_, score)| **score > 0.0 && score.is_finite())
        .map(|(&id, &score)| (id, score))
        .collect();
    ranked.sort_by(|left, right| match right.1.total_cmp(&left.1) {
        Ordering::Equal => left.0.cmp(right.0),
        other => other,
    });
    ranked
        .into_iter()
        .enumerate()
        .map(|(index, (id, _))| (id, index + 1))
        .collect()
}

fn set_contains_norm(set: &HashSet<String>, raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii() && !b.is_ascii_uppercase())
    {
        return set.contains(trimmed);
    }
    set.contains(&trimmed.to_lowercase())
}

fn entity_overlap_score(fact: &CanonicalFact, focus_norms: &HashSet<String>) -> f32 {
    if focus_norms.is_empty() {
        return 0.0;
    }
    let mut total = 1_usize;
    let mut hits = usize::from(set_contains_norm(focus_norms, &fact.subject_id));

    if let Some(place_id) = &fact.place_id
        && !place_id.eq_ignore_ascii_case(&fact.subject_id)
    {
        total += 1;
        if set_contains_norm(focus_norms, place_id) {
            hits += 1;
        }
    }
    for rel in &fact.related_ids {
        if rel.eq_ignore_ascii_case(&fact.subject_id)
            || fact
                .place_id
                .as_deref()
                .is_some_and(|place| rel.eq_ignore_ascii_case(place))
        {
            continue;
        }
        total += 1;
        if set_contains_norm(focus_norms, rel) {
            hits += 1;
        }
    }
    (hits as f32 / total as f32).min(1.0)
}

fn eq_norm(raw: &str, normalized_target: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_ascii() && normalized_target.is_ascii() {
        trimmed.eq_ignore_ascii_case(normalized_target)
    } else {
        trimmed.to_lowercase() == normalized_target
    }
}

fn for_each_lexical_token(text: &str, mut visit: impl FnMut(&str) -> bool) {
    let mut ascii_buf = [0_u8; 64];
    for raw in text.split(|ch: char| !ch.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        if raw.is_ascii() {
            if raw.len() == 1 && !raw.as_bytes()[0].is_ascii_digit() {
                continue;
            }
            if raw.len() <= ascii_buf.len() {
                for (dst, &src) in ascii_buf.iter_mut().zip(raw.as_bytes()) {
                    *dst = src.to_ascii_lowercase();
                }
                if let Ok(token) = std::str::from_utf8(&ascii_buf[..raw.len()])
                    && !visit(token)
                {
                    return;
                }
                continue;
            }
        }
        let lower = raw.to_lowercase();
        let is_digit_token = lower.chars().all(|ch| ch.is_ascii_digit());
        if !is_digit_token && lower.len() < 2 {
            continue;
        }
        if !visit(&lower) {
            return;
        }
    }
}

fn quick_affinity(
    fact: &CanonicalFact,
    query_tokens: &HashSet<&str>,
    focus_norms: &HashSet<String>,
    current_place_norm: Option<&str>,
) -> f32 {
    let mut score = entity_overlap_score(fact, focus_norms);
    if let Some(place_norm) = current_place_norm
        && fact
            .place_id
            .as_deref()
            .is_some_and(|place| eq_norm(place, place_norm))
    {
        score += 0.5;
    }
    if !query_tokens.is_empty() {
        let mut hits = 0_usize;
        for_each_lexical_token(&fact.text, |token| {
            if query_tokens.contains(token) {
                hits += 1;
                if hits >= 4 {
                    return false;
                }
            }
            true
        });
        score += (hits as f32 * 0.25).min(1.0);
    }
    score
}

pub(crate) fn cosine_similarity(left: &[f32], right: &[f32]) -> Option<f32> {
    if left.is_empty() || left.len() != right.len() {
        return None;
    }
    let mut dot = 0.0_f32;
    let mut norm_left = 0.0_f32;
    let mut norm_right = 0.0_f32;
    for (&a, &b) in left.iter().zip(right.iter()) {
        if !a.is_finite() || !b.is_finite() {
            return None;
        }
        dot += a * b;
        norm_left += a * a;
        norm_right += b * b;
    }
    let denom = norm_left.sqrt() * norm_right.sqrt();
    if denom <= f32::EPSILON {
        return Some(0.0);
    }
    Some((dot / denom).clamp(-1.0, 1.0))
}

fn estimate_fact_chars(fact: &CanonicalFact) -> usize {
    fact.text.len() + fact.subject_id.len() + 24
}

fn estimate_entity_chars(card: &EntityCard) -> usize {
    card.display_name.len()
        + card.summary.len()
        + card.look.as_deref().map_or(0, str::len)
        + card.visual_condition.as_deref().map_or(0, str::len)
        + 32
}

fn estimate_history_chars(entry: &WorldHistoryEntry) -> usize {
    entry.era.len()
        + entry.title.len()
        + entry.summary.len()
        + entry
            .lingering_effects
            .iter()
            .map(String::len)
            .sum::<usize>()
        + entry
            .hooks_into_present
            .iter()
            .map(String::len)
            .sum::<usize>()
        + 24
}
