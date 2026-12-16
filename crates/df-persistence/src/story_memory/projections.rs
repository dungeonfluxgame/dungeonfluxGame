use std::fmt::Write as _;

use sha2::{Digest, Sha256};
use tokio_postgres::Row;

use df_knowledge::memory::{
    CanonicalFact, EntityDossier, EntityId, FactKind, FactStatus, FactVisibility, MemoryAudience,
    MemoryError, StorageCause, compute_fact_digest, normalize_entity_id,
};

use super::sql::{Params, event_from_row, limit_of};
use super::types::{
    DossierRow, Entities, EventKind, MAXIMUM_BODY_CHARACTERS, NewEvent, Status, StoredEvent,
    StoryMemoryError, Visibility,
};

pub(super) const DEFAULT_EMBEDDING_MODEL: &str = "text-embedding-3-small";
pub(super) const FACT_SOURCE: &str = "canonical_fact";
pub(super) const PRIVATE_TO_DM_ONLY: &str = "__dm_only__";
pub(super) const PRIVATE_TO_WITNESSED: &str = "__witnessed__";
pub(super) const PRIVATE_TO_MULTI: &str = "__private__";
const MAXIMUM_WITNESS_ENTITY_IDS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BitemporalRowMeta {
    pub(super) source_seq: Option<i64>,
    pub(super) witness_entity_ids: Vec<String>,
    pub(super) valid_from_world_min: i64,
    pub(super) valid_until_world_min: Option<i64>,
    pub(super) salience: i16,
    pub(super) fact_kind: Option<String>,
    pub(super) reveal_conditions: Option<String>,
    pub(super) superseded_by_key: Option<String>,
}

fn fact_kind_to_event_kind(kind: FactKind) -> EventKind {
    match kind {
        FactKind::Event => EventKind::Narration,
        FactKind::History | FactKind::Lore | FactKind::Secret => EventKind::CanonFact,
        FactKind::Relationship => EventKind::GrievanceAttitude,
        FactKind::Promise | FactKind::Lead => EventKind::PromiseThread,
        FactKind::RoomFeature => EventKind::SceneChange,
        FactKind::TradeOrPrice => EventKind::Transaction,
        FactKind::Condition | FactKind::Ruling => EventKind::ActionRuling,
    }
}

fn event_kind_to_fact_kind(fact_kind: Option<&str>, kind: EventKind) -> FactKind {
    if let Some(parsed) = fact_kind.and_then(FactKind::from_key) {
        return parsed;
    }
    match kind {
        EventKind::HeroSpeech
        | EventKind::NpcSpeech
        | EventKind::Narration
        | EventKind::CombatOutcome => FactKind::Event,
        EventKind::ActionRuling | EventKind::CheckRoll => FactKind::Ruling,
        EventKind::SceneChange => FactKind::RoomFeature,
        EventKind::CanonFact => FactKind::Lore,
        EventKind::GrievanceAttitude => FactKind::Relationship,
        EventKind::PromiseThread => FactKind::Promise,
        EventKind::Transaction => FactKind::TradeOrPrice,
    }
}

pub(super) fn clean_witness_ids(ids: &[EntityId]) -> Vec<String> {
    let mut out = Vec::with_capacity(ids.len().min(MAXIMUM_WITNESS_ENTITY_IDS));
    for id in ids {
        if out.len() >= MAXIMUM_WITNESS_ENTITY_IDS {
            break;
        }
        let normalized: String = normalize_entity_id(id).chars().take(128).collect();
        if !normalized.is_empty() && !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    out
}

pub(super) fn fact_visibility_to_columns(
    visibility: &FactVisibility,
    witness_ids: &[EntityId],
) -> (Visibility, Option<String>, Vec<String>) {
    match visibility {
        FactVisibility::Public => (Visibility::Public, None, clean_witness_ids(witness_ids)),
        FactVisibility::Party => (Visibility::Party, None, clean_witness_ids(witness_ids)),
        FactVisibility::WitnessedOnly => (
            Visibility::Private,
            Some(PRIVATE_TO_WITNESSED.to_owned()),
            clean_witness_ids(witness_ids),
        ),
        FactVisibility::PrivateTo(recipients) => {
            let cleaned = clean_witness_ids(recipients);
            let private_to = if cleaned.len() == 1 {
                cleaned[0].clone()
            } else {
                PRIVATE_TO_MULTI.to_owned()
            };
            (Visibility::Private, Some(private_to), cleaned)
        }
        FactVisibility::DmOnly => (
            Visibility::Private,
            Some(PRIVATE_TO_DM_ONLY.to_owned()),
            Vec::new(),
        ),
    }
}

pub(super) fn columns_to_fact_visibility(
    visibility: Visibility,
    private_to: Option<&str>,
    witness_entity_ids: &[String],
) -> FactVisibility {
    match visibility {
        Visibility::Public => FactVisibility::Public,
        Visibility::Party => FactVisibility::Party,
        Visibility::Private => match private_to {
            Some(PRIVATE_TO_DM_ONLY) | None => FactVisibility::DmOnly,
            Some(PRIVATE_TO_WITNESSED) => FactVisibility::WitnessedOnly,
            Some(PRIVATE_TO_MULTI) => FactVisibility::PrivateTo(witness_entity_ids.to_vec()),
            Some(recipient) => {
                let mut recipients = witness_entity_ids.to_vec();
                let normalized = normalize_entity_id(recipient);
                if !normalized.is_empty() && !recipients.contains(&normalized) {
                    recipients.insert(0, normalized);
                }
                FactVisibility::PrivateTo(recipients)
            }
        },
    }
}

fn push_entity_by_prefix(entities: &mut Entities, raw_id: &str) {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let lowered = trimmed.to_lowercase();
    if lowered.starts_with("hero:") {
        entities.hero.push(lowered);
    } else if lowered.starts_with("place:") {
        entities.place.push(lowered);
    } else if lowered.starts_with("item:") {
        entities.item.push(lowered);
    } else {
        entities.npc.push(lowered);
    }
}

fn entities_from_fact(fact: &CanonicalFact) -> Entities {
    let mut entities = Entities::default();
    push_entity_by_prefix(&mut entities, &fact.subject_id);
    for related in &fact.related_ids {
        push_entity_by_prefix(&mut entities, related);
    }
    if let Some(place_id) = &fact.place_id {
        let normalized = normalize_entity_id(place_id);
        if !normalized.is_empty() {
            entities.place.push(normalized);
        }
    }
    entities.normalised()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.trim().chars().take(max_chars).collect()
}

pub(super) fn canonical_fact_to_new_event(run_id: &str, fact: &CanonicalFact) -> NewEvent {
    let (visibility, private_to, _) =
        fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
    NewEvent {
        run_id: run_id.to_owned(),
        natural_key: truncate_chars(&fact.id, 256),
        source: FACT_SOURCE.to_owned(),
        source_epoch: None,
        source_seq: i64::try_from(fact.source_turn_seq).ok(),
        game_revision: Some(i64::from(fact.created_turn)),
        kind: fact_kind_to_event_kind(fact.kind),
        visibility,
        private_to,
        text: truncate_chars(&fact.text, MAXIMUM_BODY_CHARACTERS),
        scene: fact
            .place_id
            .as_deref()
            .map(|place| truncate_chars(&normalize_entity_id(place), 128))
            .filter(|place| !place.is_empty()),
        entities: entities_from_fact(fact),
        rebuildable: false,
        supersedes: None,
    }
}

pub(super) fn stored_event_to_canonical_fact(
    event: &StoredEvent,
    meta: &BitemporalRowMeta,
) -> CanonicalFact {
    let kind = event_kind_to_fact_kind(meta.fact_kind.as_deref(), event.kind);
    let status = match (event.status, event.retired_reason.as_deref()) {
        (Status::Active, _) => FactStatus::Active,
        (Status::Superseded, Some("resolved")) => FactStatus::Resolved,
        (Status::Superseded, _) => FactStatus::Superseded,
    };
    let all_entities: Vec<String> = event
        .entities
        .all()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let place_id = event
        .scene
        .clone()
        .or_else(|| event.entities.place.first().cloned());
    let subject_id = all_entities
        .first()
        .cloned()
        .or_else(|| place_id.clone())
        .unwrap_or_else(|| "world".to_owned());
    let related_ids: Vec<String> = all_entities
        .into_iter()
        .skip(1)
        .filter(|entity| {
            entity != &subject_id && place_id.as_deref().is_none_or(|place| entity != place)
        })
        .collect();
    let visibility = columns_to_fact_visibility(
        event.visibility,
        event.private_to.as_deref(),
        &meta.witness_entity_ids,
    );
    let body_digest = compute_fact_digest(kind, &subject_id, &event.text, place_id.as_deref());
    CanonicalFact {
        id: event.natural_key.clone(),
        kind,
        status,
        text: event.text.clone(),
        subject_id,
        related_ids,
        place_id,
        witness_ids: meta.witness_entity_ids.clone(),
        visibility,
        salience: u8::try_from(meta.salience).unwrap_or(3).clamp(1, 5),
        valid_from_world_min: u64::try_from(meta.valid_from_world_min).unwrap_or(0),
        valid_until_world_min: meta
            .valid_until_world_min
            .and_then(|value| u64::try_from(value).ok()),
        created_turn: event
            .game_revision
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(0),
        superseded_by: meta
            .superseded_by_key
            .clone()
            .or_else(|| event.superseded_by.map(|id| id.to_string())),
        source_turn_seq: meta
            .source_seq
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or(0),
        reveal_conditions: meta.reveal_conditions.clone(),
        body_digest,
        embedding: None,
    }
}

fn sha256_hex_64(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub(super) fn dossier_to_row(dossier: &EntityDossier) -> Option<DossierRow> {
    if !matches!(dossier.audience_tier.as_str(), "public" | "party") {
        return None;
    }
    let entity_id = truncate_chars(&normalize_entity_id(&dossier.entity_id), 128);
    let summary = truncate_chars(&dossier.summary, 4000);
    if entity_id.is_empty() || summary.is_empty() {
        return None;
    }
    let event_set_hash = if dossier.event_set_hash.chars().count() == 64 {
        dossier.event_set_hash.clone()
    } else {
        sha256_hex_64(&dossier.event_set_hash)
    };
    Some(DossierRow {
        entity_id,
        audience: dossier.audience_tier.clone(),
        event_set_hash,
        covered_ids: Vec::new(),
        summary,
        writer: "narrative_v2".to_owned(),
    })
}

pub(super) fn row_to_dossier(row: DossierRow) -> EntityDossier {
    EntityDossier {
        entity_id: row.entity_id,
        audience_tier: row.audience,
        event_set_hash: row.event_set_hash,
        covered_fact_count: u32::try_from(row.covered_ids.len()).unwrap_or(u32::MAX),
        summary: row.summary,
        updated_turn: 0,
    }
}

fn private_witness_sql(entity_param: &str) -> String {
    format!(
        "(m.visibility = 'private' \
         AND m.private_to IS DISTINCT FROM '{PRIVATE_TO_DM_ONLY}' \
         AND ({entity_param}::text = ANY(m.witness_entity_ids) \
              OR (m.private_to NOT IN ('{PRIVATE_TO_WITNESSED}', '{PRIVATE_TO_MULTI}') \
                  AND m.private_to = {entity_param}::text)))"
    )
}

/// Builds the SQL audience-isolation predicate applied strictly before vector/FTS ranking.
pub(super) fn memory_audience_sql_clause(audience: &MemoryAudience, params: &mut Params) -> String {
    match audience {
        MemoryAudience::Dm => "TRUE".to_owned(),
        MemoryAudience::Public => "m.visibility = 'public'".to_owned(),
        MemoryAudience::Party => "m.visibility IN ('public', 'party')".to_owned(),
        MemoryAudience::Member(member_id) => {
            let member = params.add(normalize_entity_id(member_id));
            format!(
                "(m.visibility IN ('public', 'party') OR {})",
                private_witness_sql(&member)
            )
        }
        MemoryAudience::Npc(npc_id) => {
            let npc = params.add(normalize_entity_id(npc_id));
            format!("(m.visibility = 'public' OR {})", private_witness_sql(&npc))
        }
    }
}

/// Combines run isolation, strict audience pre-filtering, and bi-temporal validity bounds.
pub(super) fn bitemporal_scope_clause(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    params: &mut Params,
) -> String {
    let run_param = params.add(run_id.to_owned());
    let audience_clause = memory_audience_sql_clause(audience, params);
    let temporal_clause = match world_min {
        Some(minute) => {
            let minute_i64 = i64::try_from(minute).unwrap_or(i64::MAX);
            let wm = params.add(minute_i64);
            format!(
                "m.retired_reason IS DISTINCT FROM 'rewound' \
                 AND m.retired_reason IS DISTINCT FROM 'erased' \
                 AND m.valid_from_world_min <= {wm}::bigint \
                 AND (m.valid_until_world_min IS NULL OR m.valid_until_world_min > {wm}::bigint)"
            )
        }
        None => "m.status = 'active' AND m.valid_until_world_min IS NULL \
                 AND m.retired_reason IS DISTINCT FROM 'erased'"
            .to_owned(),
    };
    format!("m.run_id = {run_param} AND {audience_clause} AND {temporal_clause}")
}

pub(super) fn bitemporal_event_columns(vector: bool) -> &'static str {
    if vector {
        "m.event_id, m.run_id, m.natural_key, m.source, m.game_revision, \
         (extract(epoch FROM m.created_at) * 1000)::bigint AS created_ms, m.kind, m.visibility, \
         m.private_to, m.body, m.scene, m.npc_ids, m.hero_ids, m.place_ids, m.item_ids, \
         m.rebuildable, m.status, m.supersedes_id, m.superseded_by, m.retired_reason, \
         m.embedding_model, (m.embedding IS NOT NULL) AS embedded, \
         m.source_seq, m.witness_entity_ids, m.valid_from_world_min, m.valid_until_world_min, \
         m.salience, m.fact_kind, m.reveal_conditions, \
         (SELECT s.natural_key FROM df_story.story_memory s WHERE s.event_id = m.superseded_by) \
         AS superseded_by_key"
    } else {
        "m.event_id, m.run_id, m.natural_key, m.source, m.game_revision, \
         (extract(epoch FROM m.created_at) * 1000)::bigint AS created_ms, m.kind, m.visibility, \
         m.private_to, m.body, m.scene, m.npc_ids, m.hero_ids, m.place_ids, m.item_ids, \
         m.rebuildable, m.status, m.supersedes_id, m.superseded_by, m.retired_reason, \
         NULL::text AS embedding_model, false AS embedded, \
         m.source_seq, m.witness_entity_ids, m.valid_from_world_min, m.valid_until_world_min, \
         m.salience, m.fact_kind, m.reveal_conditions, \
         (SELECT s.natural_key FROM df_story.story_memory s WHERE s.event_id = m.superseded_by) \
         AS superseded_by_key"
    }
}

pub(super) fn bitemporal_fact_from_row(row: &Row) -> Result<CanonicalFact, StoryMemoryError> {
    let invalid = |_| StoryMemoryError::Invalid("stored bitemporal fact shape");
    let event = event_from_row(row)?;
    let meta = BitemporalRowMeta {
        source_seq: row.try_get("source_seq").map_err(invalid)?,
        witness_entity_ids: row.try_get("witness_entity_ids").map_err(invalid)?,
        valid_from_world_min: row.try_get("valid_from_world_min").map_err(invalid)?,
        valid_until_world_min: row.try_get("valid_until_world_min").map_err(invalid)?,
        salience: row.try_get("salience").map_err(invalid)?,
        fact_kind: row.try_get("fact_kind").map_err(invalid)?,
        reveal_conditions: row.try_get("reveal_conditions").map_err(invalid)?,
        superseded_by_key: row.try_get("superseded_by_key").map_err(invalid)?,
    };
    Ok(stored_event_to_canonical_fact(&event, &meta))
}

pub(super) fn bitemporal_fts_sql(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    query_words: String,
    limit: usize,
    vector: bool,
    params: &mut Params,
) -> String {
    let scope = bitemporal_scope_clause(run_id, audience, world_min, params);
    let words = params.add(query_words);
    format!(
        "SELECT {} FROM df_story.story_memory m, \
         (SELECT websearch_to_tsquery('english', {words}::text) AS query) q \
         WHERE {scope} AND m.body_tsv @@ q.query \
         ORDER BY ts_rank_cd(m.body_tsv, q.query) DESC, m.salience DESC, m.event_id DESC \
         LIMIT {}",
        bitemporal_event_columns(vector),
        limit_of(limit),
    )
}

pub(super) fn bitemporal_vector_sql(
    run_id: &str,
    audience: &MemoryAudience,
    world_min: Option<u64>,
    model: &str,
    literal: String,
    limit: usize,
    params: &mut Params,
) -> String {
    let scope = bitemporal_scope_clause(run_id, audience, world_min, params);
    let vec_param = params.add(literal);
    let model_param = params.add(model.to_owned());
    format!(
        "SELECT {} FROM (\
            SELECT m.event_id, (1 - (m.embedding <=> {vec_param}::text::vector))::float8 AS score \
            FROM df_story.story_memory m \
            WHERE {scope} AND m.embedding IS NOT NULL AND m.embedding_model = {model_param}::text \
            ORDER BY m.embedding <=> {vec_param}::text::vector LIMIT {}\
         ) nearest \
         JOIN df_story.story_memory m ON m.event_id = nearest.event_id \
         ORDER BY nearest.score DESC, m.event_id DESC",
        bitemporal_event_columns(true),
        limit_of(limit),
    )
}

pub(super) fn map_story_memory_error(error: StoryMemoryError) -> MemoryError {
    let cause = match &error {
        StoryMemoryError::Connect(_) | StoryMemoryError::Timeout => {
            StorageCause::BackendUnavailable
        }
        StoryMemoryError::Invalid(_) => StorageCause::Serialization,
        StoryMemoryError::Database(_) => StorageCause::WriteFailed,
    };
    MemoryError::Storage {
        cause,
        detail: error.to_string(),
    }
}
