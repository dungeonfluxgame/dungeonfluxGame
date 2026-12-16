use std::fmt::Write as _;

use super::sql::{
    Params, configure_hnsw_search, event_columns, event_from_row, limit_of, or_query,
    relevance_clause, scope_clause, scored,
};
use super::store::StoryMemoryDb;
use super::types::{
    Counts, DossierRow, MAXIMUM_QUERY_EVENTS, PendingEmbedding, RecallRecord, Relevance, Scope,
    Scored, Status, StoredEvent, StoryMemoryError, database, vector_literal,
};

impl StoryMemoryDb {
    /// The oldest events with no vector for `model` (none yet, or one from another model).
    pub async fn pending_embeddings(
        &self,
        run_id: &str,
        model: &str,
        limit: usize,
    ) -> Result<Vec<PendingEmbedding>, StoryMemoryError> {
        if !self.vector {
            return Ok(Vec::new());
        }
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let rows = client
                .query(
                    "SELECT event_id, body FROM df_story.story_memory \
                     WHERE run_id = $1 AND retired_reason IS DISTINCT FROM 'erased' \
                     AND (embedding IS NULL OR embedding_model IS DISTINCT FROM $2) \
                     ORDER BY event_id LIMIT $3",
                    &[
                        &run_id,
                        &model,
                        &i64::try_from(limit.clamp(1, 256)).unwrap_or(64),
                    ],
                )
                .await
                .map_err(database)?;
            rows.iter()
                .map(|row| {
                    Ok(PendingEmbedding {
                        event_id: row.try_get(0).map_err(database)?,
                        text: row.try_get(1).map_err(database)?,
                    })
                })
                .collect()
        })
        .await
    }

    /// The events nearest `query` by cosine similarity among those embedded by `model`, inside
    /// the scope. The audience filter is part of the SQL; `hnsw.iterative_scan` keeps a filtered
    /// search from running dry when the index is on.
    pub async fn vector_search(
        &self,
        scope: &Scope,
        model: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<Scored>, StoryMemoryError> {
        if !self.vector {
            return Ok(Vec::new());
        }
        let literal = vector_literal(query)?;
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            configure_hnsw_search(&transaction).await?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let vector = params.add(literal);
            let model = params.add(model.to_owned());
            let sql = format!(
                "SELECT event_id, score FROM (\
                    SELECT event_id, (1 - (embedding <=> {vector}::text::vector))::float8 AS score \
                    FROM df_story.story_memory \
                    WHERE {clause} AND embedding IS NOT NULL AND embedding_model = {model}::text \
                    ORDER BY embedding <=> {vector}::text::vector LIMIT {limit}\
                 ) nearest ORDER BY score DESC, event_id DESC",
                limit = limit_of(limit)
            );
            let rows = transaction
                .query(&sql, &params.refs())
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            scored(&rows)
        })
        .await
    }

    /// Candidate generation by full text: the events sharing words with `query`, best first. It
    /// proposes candidates for the engine to fuse with the vector ranking; it never decides what
    /// a candidate means.
    pub async fn text_search(
        &self,
        scope: &Scope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Scored>, StoryMemoryError> {
        let words = or_query(query);
        if words.is_empty() {
            return Ok(Vec::new());
        }
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let words = params.add(words);
            let sql = format!(
                "SELECT event_id, ts_rank_cd(body_tsv, q.query)::float8 AS score \
                 FROM df_story.story_memory, \
                 (SELECT websearch_to_tsquery('english', {words}::text) AS query) q \
                 WHERE {clause} AND body_tsv @@ q.query \
                 ORDER BY score DESC, event_id DESC LIMIT {limit}",
                limit = limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            scored(&rows)
        })
        .await
    }

    /// Events inside the scope that bear on `relevance`, newest first.
    pub async fn select_events(
        &self,
        scope: &Scope,
        relevance: &Relevance,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let mut clause = scope_clause(scope, &mut params);
            if let Some(extra) = relevance_clause(relevance, &mut params) {
                let _ = write!(clause, " AND {extra}");
            }
            let sql = format!(
                "SELECT {} FROM df_story.story_memory WHERE {clause} \
                 ORDER BY event_id DESC LIMIT {}",
                event_columns(self.vector),
                limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(event_from_row).collect()
        })
        .await
    }

    /// The listed events that the scope may see, in the order asked.
    pub async fn events_by_ids(
        &self,
        scope: &Scope,
        ids: &[i64],
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = ids.iter().copied().take(MAXIMUM_QUERY_EVENTS).collect();
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let wanted = params.add(ids.clone());
            let sql = format!(
                "SELECT {} FROM df_story.story_memory \
                 WHERE {clause} AND event_id = ANY({wanted}::bigint[])",
                event_columns(self.vector)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            let mut found: Vec<StoredEvent> =
                rows.iter().map(event_from_row).collect::<Result<_, _>>()?;
            found.sort_by_key(|event| ids.iter().position(|id| *id == event.event_id));
            Ok(found)
        })
        .await
    }

    /// One event of the run whatever its audience: the operator's view (the dev surface only).
    pub async fn operator_event(
        &self,
        run_id: &str,
        event_id: i64,
    ) -> Result<Option<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let sql = format!(
                "SELECT {} FROM df_story.story_memory WHERE run_id = $1 AND event_id = $2",
                event_columns(self.vector)
            );
            let row = client
                .query_opt(&sql, &[&run_id, &event_id])
                .await
                .map_err(database)?;
            row.as_ref().map(event_from_row).transpose()
        })
        .await
    }

    /// The id and status of every event that names `entity` inside the scope, oldest first (the
    /// input of an event-set hash). Bounded; a set larger than the bound reports `None`.
    pub async fn entity_event_ids(
        &self,
        scope: &Scope,
        entity: &str,
    ) -> Result<Option<Vec<(i64, Status)>>, StoryMemoryError> {
        const BOUND: i64 = 5000;
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let entity = params.add(entity.to_owned());
            let sql = format!(
                "SELECT event_id, status FROM df_story.story_memory \
                 WHERE {clause} AND {entity}::text = ANY(entity_ids) ORDER BY event_id LIMIT {}",
                BOUND + 1
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            if rows.len() as i64 > BOUND {
                return Ok(None);
            }
            rows.iter()
                .map(|row| {
                    let status: &str = row.try_get(1).map_err(database)?;
                    Ok((
                        row.try_get(0).map_err(database)?,
                        Status::from_stored(status),
                    ))
                })
                .collect::<Result<Vec<_>, StoryMemoryError>>()
                .map(Some)
        })
        .await
    }

    /// A page of the events that name `entity`, oldest first, after `after_id`.
    pub async fn entity_events(
        &self,
        scope: &Scope,
        entity: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let clause = scope_clause(scope, &mut params);
            let entity = params.add(entity.to_owned());
            let after = params.add(after_id);
            let sql = format!(
                "SELECT {} FROM df_story.story_memory \
                 WHERE {clause} AND {entity}::text = ANY(entity_ids) \
                 AND event_id > {after}::bigint \
                 ORDER BY event_id LIMIT {}",
                event_columns(self.vector),
                limit_of(limit)
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(event_from_row).collect()
        })
        .await
    }

    /// The counts the status view and the start-up line report.
    pub async fn counts(&self, run_id: &str, model: &str) -> Result<Counts, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut counts = Counts::default();
            let rows = client
                .query(
                    "SELECT kind, count(*) FILTER (WHERE status = 'active'), \
                            count(*) FILTER (WHERE status = 'superseded') \
                     FROM df_story.story_memory WHERE run_id = $1 GROUP BY kind ORDER BY kind",
                    &[&run_id],
                )
                .await
                .map_err(database)?;
            for row in &rows {
                let (active, superseded): (i64, i64) = (
                    row.try_get(1).map_err(database)?,
                    row.try_get(2).map_err(database)?,
                );
                counts.total += active + superseded;
                counts
                    .by_kind
                    .push((row.try_get(0).map_err(database)?, active, superseded));
            }
            counts.rebuildable = client
                .query_one(
                    "SELECT count(*) FROM df_story.story_memory WHERE run_id = $1 AND rebuildable",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if self.vector {
                let row = client
                    .query_one(
                        "SELECT count(*) FILTER (WHERE embedding IS NOT NULL), \
                                count(*) FILTER (WHERE retired_reason IS DISTINCT FROM 'erased' \
                                    AND (embedding IS NULL \
                                    OR embedding_model IS DISTINCT FROM $2)) \
                         FROM df_story.story_memory WHERE run_id = $1",
                        &[&run_id, &model],
                    )
                    .await
                    .map_err(database)?;
                counts.embedded = row.try_get(0).map_err(database)?;
                counts.backlog = row.try_get(1).map_err(database)?;
                let rows = client
                    .query(
                        "SELECT embedding_model, count(*) FROM df_story.story_memory \
                         WHERE run_id = $1 AND embedding IS NOT NULL GROUP BY 1 ORDER BY 1",
                        &[&run_id],
                    )
                    .await
                    .map_err(database)?;
                for row in &rows {
                    counts.models.push((
                        row.try_get(0).map_err(database)?,
                        row.try_get(1).map_err(database)?,
                    ));
                }
            }
            counts.recalls = client
                .query_one(
                    "SELECT count(*) FROM df_story.memory_recalls WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            counts.dossiers = client
                .query_one(
                    "SELECT count(*) FROM df_story.entity_dossiers WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            Ok(counts)
        })
        .await
    }

    /// A recorded recall, for a replay that makes no provider call.
    pub async fn recall(
        &self,
        run_id: &str,
        recall_id: i64,
    ) -> Result<Option<RecallRecord>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let row = client
                .query_opt(
                    "SELECT purpose, scene, speaker, addressee, audience, query_text, mode, \
                            embedding_model, query_vector_digest, pinned_ids, related_ids, scores, \
                            pack_text \
                     FROM df_story.memory_recalls WHERE run_id = $1 AND recall_id = $2",
                    &[&run_id, &recall_id],
                )
                .await
                .map_err(database)?;
            row.map(|row| {
                Ok(RecallRecord {
                    run_id: run_id.to_owned(),
                    purpose: row.try_get(0).map_err(database)?,
                    scene: row.try_get(1).map_err(database)?,
                    speaker: row.try_get(2).map_err(database)?,
                    addressee: row.try_get(3).map_err(database)?,
                    audience: row.try_get(4).map_err(database)?,
                    query_text: row.try_get(5).map_err(database)?,
                    mode: row.try_get(6).map_err(database)?,
                    embedding_model: row.try_get(7).map_err(database)?,
                    query_vector_digest: row.try_get(8).map_err(database)?,
                    pinned_ids: row.try_get(9).map_err(database)?,
                    related_ids: row.try_get(10).map_err(database)?,
                    scores: row.try_get(11).map_err(database)?,
                    pack_text: row.try_get(12).map_err(database)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn dossier(
        &self,
        run_id: &str,
        entity: &str,
        audience: &str,
    ) -> Result<Option<DossierRow>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let row = client
                .query_opt(
                    "SELECT event_set_hash, covered_ids, summary, writer \
                     FROM df_story.entity_dossiers \
                     WHERE run_id = $1 AND entity_id = $2 AND audience = $3",
                    &[&run_id, &entity, &audience],
                )
                .await
                .map_err(database)?;
            row.map(|row| {
                Ok(DossierRow {
                    entity_id: entity.to_owned(),
                    audience: audience.to_owned(),
                    event_set_hash: row.try_get(0).map_err(database)?,
                    covered_ids: row.try_get(1).map_err(database)?,
                    summary: row.try_get(2).map_err(database)?,
                    writer: row.try_get(3).map_err(database)?,
                })
            })
            .transpose()
        })
        .await
    }
}
