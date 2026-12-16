use std::fmt::Write as _;

use tokio_postgres::{Row, Transaction, types::ToSql};

use super::types::{
    EMBEDDING_DIMENSIONS, Entities, EventKind, MAXIMUM_QUERY_EVENTS, Relevance, Scope, Scored,
    Status, StoredEvent, StoryMemoryError, Visibility, database, vector_literal,
};

#[derive(Default)]
pub(super) struct Params {
    pub(super) values: Vec<Box<dyn ToSql + Sync + Send>>,
}

impl Params {
    pub(super) fn add<T: ToSql + Sync + Send + 'static>(&mut self, value: T) -> String {
        self.values.push(Box::new(value));
        format!("${}", self.values.len())
    }

    pub(super) fn refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.values
            .iter()
            .map(|value| &**value as &(dyn ToSql + Sync))
            .collect()
    }
}

pub(super) fn event_columns(vector: bool) -> &'static str {
    if vector {
        "event_id, run_id, natural_key, source, game_revision, \
         (extract(epoch FROM created_at) * 1000)::bigint AS created_ms, kind, visibility, \
         private_to, body, scene, npc_ids, hero_ids, place_ids, item_ids, rebuildable, status, \
         supersedes_id, superseded_by, retired_reason, \
         embedding_model, (embedding IS NOT NULL) AS embedded"
    } else {
        "event_id, run_id, natural_key, source, game_revision, \
         (extract(epoch FROM created_at) * 1000)::bigint AS created_ms, kind, visibility, \
         private_to, body, scene, npc_ids, hero_ids, place_ids, item_ids, rebuildable, status, \
         supersedes_id, superseded_by, retired_reason, \
         NULL::text AS embedding_model, false AS embedded"
    }
}

pub(super) fn event_from_row(row: &Row) -> Result<StoredEvent, StoryMemoryError> {
    let invalid_stored_row = |_| StoryMemoryError::Invalid("stored event shape");
    let kind: &str = row.try_get("kind").map_err(invalid_stored_row)?;
    let visibility: &str = row.try_get("visibility").map_err(invalid_stored_row)?;
    let status: &str = row.try_get("status").map_err(invalid_stored_row)?;
    Ok(StoredEvent {
        event_id: row.try_get("event_id").map_err(invalid_stored_row)?,
        run_id: row.try_get("run_id").map_err(invalid_stored_row)?,
        natural_key: row.try_get("natural_key").map_err(invalid_stored_row)?,
        source: row.try_get("source").map_err(invalid_stored_row)?,
        game_revision: row.try_get("game_revision").map_err(invalid_stored_row)?,
        created_ms: row.try_get("created_ms").map_err(invalid_stored_row)?,
        kind: EventKind::parse(kind).ok_or(StoryMemoryError::Invalid("stored kind"))?,
        visibility: Visibility::parse(visibility)
            .ok_or(StoryMemoryError::Invalid("stored visibility"))?,
        private_to: row.try_get("private_to").map_err(invalid_stored_row)?,
        text: row.try_get("body").map_err(invalid_stored_row)?,
        scene: row.try_get("scene").map_err(invalid_stored_row)?,
        entities: Entities {
            npc: row.try_get("npc_ids").map_err(invalid_stored_row)?,
            hero: row.try_get("hero_ids").map_err(invalid_stored_row)?,
            place: row.try_get("place_ids").map_err(invalid_stored_row)?,
            item: row.try_get("item_ids").map_err(invalid_stored_row)?,
        },
        rebuildable: row.try_get("rebuildable").map_err(invalid_stored_row)?,
        status: Status::from_stored(status),
        supersedes_id: row.try_get("supersedes_id").map_err(invalid_stored_row)?,
        superseded_by: row.try_get("superseded_by").map_err(invalid_stored_row)?,
        retired_reason: row.try_get("retired_reason").map_err(invalid_stored_row)?,
        embedding_model: row.try_get("embedding_model").map_err(invalid_stored_row)?,
        embedded: row.try_get("embedded").map_err(invalid_stored_row)?,
    })
}

/// The WHERE clause every audience-bound read shares: the run, the audience, the status, the kinds.
pub(super) fn scope_clause(scope: &Scope, params: &mut Params) -> String {
    let (party, member) = scope.audience.sql_parts();
    let run_id_parameter = params.add(scope.run_id.clone());
    let party_visible_parameter = params.add(party);
    let member_id_parameter = params.add(member);
    let include_superseded_parameter = params.add(scope.include_superseded);
    let mut clause = format!(
        "run_id = {run_id_parameter} AND (visibility = 'public' \
         OR (visibility = 'party' AND {party_visible_parameter}::boolean) \
         OR (visibility = 'private' AND private_to = {member_id_parameter}::text)) \
         AND ({include_superseded_parameter}::boolean OR status = 'active')"
    );
    if !scope.kinds.is_empty() {
        let kinds: Vec<&'static str> = scope.kinds.iter().map(|kind| kind.label()).collect();
        let _ = write!(clause, " AND kind = ANY({}::text[])", params.add(kinds));
    }
    clause
}

pub(super) fn relevance_clause(relevance: &Relevance, params: &mut Params) -> Option<String> {
    let mut parts = Vec::new();
    if !relevance.entities.is_empty() {
        parts.push(format!(
            "entity_ids && {}::text[]",
            params.add(relevance.entities.clone())
        ));
    }
    if let Some(scene) = &relevance.scene {
        parts.push(format!("scene = {}::text", params.add(scene.clone())));
    }
    if relevance.unattached {
        parts.push("cardinality(entity_ids) = 0".to_owned());
    }
    (!parts.is_empty()).then(|| format!("({})", parts.join(" OR ")))
}

pub(super) fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit.clamp(1, MAXIMUM_QUERY_EVENTS)).unwrap_or(64)
}

/// The words of a query as an OR search (`websearch_to_tsquery` syntax). Only letters and digits
/// survive, so a quote, a dash or an operator in player text cannot change the query's shape.
pub(super) fn or_query(text: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if words.len() >= 48 {
            break;
        }
        if word.is_empty() {
            continue;
        }
        let word = word.to_lowercase();
        if word.chars().count() >= 2 && !words.contains(&word) {
            words.push(word);
        }
    }
    words.join(" or ")
}

pub(super) fn scored(rows: &[Row]) -> Result<Vec<Scored>, StoryMemoryError> {
    rows.iter()
        .map(|row| {
            Ok(Scored {
                event_id: row.try_get(0).map_err(database)?,
                score: row.try_get(1).map_err(database)?,
            })
        })
        .collect()
}

pub(super) fn optional_vector_literal(
    vector_enabled: bool,
    embedding: Option<&[f32]>,
) -> Result<Option<String>, StoryMemoryError> {
    if !vector_enabled {
        return Ok(None);
    }
    match embedding {
        Some(vec) if vec.len() == EMBEDDING_DIMENSIONS => Ok(Some(vector_literal(vec)?)),
        _ => Ok(None),
    }
}

pub(super) async fn configure_hnsw_search(
    transaction: &Transaction<'_>,
) -> Result<(), StoryMemoryError> {
    transaction
        .batch_execute("SET LOCAL hnsw.ef_search = 100")
        .await
        .map_err(database)?;
    // Newer pgvector only; an older one refuses the setting and the search goes on without.
    let iterative = async {
        transaction.batch_execute("SAVEPOINT iterative").await?;
        if transaction
            .batch_execute("SET LOCAL hnsw.iterative_scan = 'relaxed_order'")
            .await
            .is_err()
        {
            transaction
                .batch_execute("ROLLBACK TO SAVEPOINT iterative")
                .await?;
        }
        Ok::<(), tokio_postgres::Error>(())
    }
    .await;
    iterative.map_err(database)
}
