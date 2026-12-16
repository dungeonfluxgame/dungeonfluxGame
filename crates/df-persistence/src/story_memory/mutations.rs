use super::store::StoryMemoryDb;
use super::types::{
    DossierRow, ERASED_TEXT, Inserted, MAXIMUM_BODY_CHARACTERS, NewEvent, RecallRecord, Removed,
    StoryMemoryError, Visibility, database, normalised_entities, vector_literal,
};

impl StoryMemoryDb {
    /// Appends events in one transaction. A natural key already stored adds nothing and reports
    /// the stored event's id.
    pub async fn insert_events(
        &self,
        events: &[NewEvent],
    ) -> Result<Vec<Inserted>, StoryMemoryError> {
        for event in events {
            let is_private = event.visibility == Visibility::Private;
            if event.text.trim().is_empty()
                || event.text.chars().count() > MAXIMUM_BODY_CHARACTERS
                || event.run_id.is_empty()
                || event.natural_key.is_empty()
                || is_private != event.private_to.is_some()
            {
                return Err(StoryMemoryError::Invalid("event fields"));
            }
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            let insert = transaction
                .prepare(
                    "INSERT INTO df_story.story_memory \
                     (run_id, natural_key, source, source_epoch, source_seq, game_revision, kind, \
                      visibility, private_to, body, body_digest, scene, npc_ids, hero_ids, \
                      place_ids, item_ids, rebuildable, supersedes_id) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                             sha256(convert_to($10, 'UTF8')), $11, $12, $13, $14, $15, $16, $17) \
                     ON CONFLICT (run_id, natural_key) DO NOTHING RETURNING event_id",
                )
                .await
                .map_err(database)?;
            let existing = transaction
                .prepare(
                    "SELECT event_id FROM df_story.story_memory \
                     WHERE run_id = $1 AND natural_key = $2",
                )
                .await
                .map_err(database)?;
            let mut out = Vec::with_capacity(events.len());
            for event in events {
                let entities = normalised_entities(&event.entities);
                let row = transaction
                    .query_opt(
                        &insert,
                        &[
                            &event.run_id,
                            &event.natural_key,
                            &event.source,
                            &event.source_epoch,
                            &event.source_seq,
                            &event.game_revision,
                            &event.kind.label(),
                            &event.visibility.label(),
                            &event.private_to,
                            &event.text,
                            &event.scene,
                            &entities.npc,
                            &entities.hero,
                            &entities.place,
                            &entities.item,
                            &event.rebuildable,
                            &event.supersedes,
                        ],
                    )
                    .await
                    .map_err(database)?;
                match row {
                    Some(row) => {
                        let event_id: i64 = row.try_get(0).map_err(database)?;
                        if let Some(old) = event.supersedes {
                            transaction
                                .execute(
                                    "UPDATE df_story.story_memory SET status = 'superseded', \
                                     superseded_by = $3 WHERE run_id = $1 AND event_id = $2 \
                                     AND status = 'active'",
                                    &[&event.run_id, &old, &event_id],
                                )
                                .await
                                .map_err(database)?;
                        }
                        out.push(Inserted {
                            event_id,
                            created: true,
                        });
                    }
                    None => {
                        let row = transaction
                            .query_one(&existing, &[&event.run_id, &event.natural_key])
                            .await
                            .map_err(database)?;
                        out.push(Inserted {
                            event_id: row.try_get(0).map_err(database)?,
                            created: false,
                        });
                    }
                }
            }
            transaction.commit().await.map_err(database)?;
            Ok(out)
        })
        .await
    }

    /// Stores vectors made by `model`. Returns how many rows took one (an erased row does not).
    pub async fn store_embeddings(
        &self,
        run_id: &str,
        model: &str,
        items: &[(i64, Vec<f32>)],
    ) -> Result<u64, StoryMemoryError> {
        if !self.vector {
            return Err(StoryMemoryError::Invalid("vector extension unavailable"));
        }
        let mut literals = Vec::with_capacity(items.len());
        for (id, vector) in items {
            literals.push((*id, vector_literal(vector)?));
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            let update = transaction
                .prepare(
                    "UPDATE df_story.story_memory SET embedding = $3::text::vector, \
                     embedding_model = $4, embedded_at = clock_timestamp() \
                     WHERE run_id = $1 AND event_id = $2 \
                     AND retired_reason IS DISTINCT FROM 'erased'",
                )
                .await
                .map_err(database)?;
            let mut stored_rows = 0;
            for (id, literal) in &literals {
                stored_rows += transaction
                    .execute(&update, &[&run_id, id, literal, &model])
                    .await
                    .map_err(database)?;
            }
            transaction.commit().await.map_err(database)?;
            Ok(stored_rows)
        })
        .await
    }

    /// Marks `old` superseded by `new` and links them. Returns whether the old event changed.
    pub async fn supersede(
        &self,
        run_id: &str,
        old: i64,
        new: i64,
    ) -> Result<bool, StoryMemoryError> {
        if old == new {
            return Err(StoryMemoryError::Invalid(
                "an event cannot supersede itself",
            ));
        }
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            let both: i64 = transaction
                .query_one(
                    "SELECT count(*) FROM df_story.story_memory \
                     WHERE run_id = $1 AND event_id IN ($2, $3)",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?
                .try_get(0)
                .map_err(database)?;
            if both != 2 {
                return Err(StoryMemoryError::Invalid("unknown event"));
            }
            let changed = transaction
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', superseded_by = $3 \
                     WHERE run_id = $1 AND event_id = $2 AND status = 'active'",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?;
            transaction
                .execute(
                    "UPDATE df_story.story_memory SET supersedes_id = $2 \
                     WHERE run_id = $1 AND event_id = $3 AND supersedes_id IS NULL",
                    &[&run_id, &old, &new],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(changed == 1)
        })
        .await
    }

    /// Retires the events a source recorded in one lifetime from sequence `from_seq` on (a
    /// development rewind abandons that future). They stay stored, no longer active.
    pub async fn retire_source_since(
        &self,
        run_id: &str,
        source: &str,
        epoch: &str,
        from_seq: i64,
        reason: &str,
    ) -> Result<u64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            client
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', retired_reason = $5 \
                     WHERE run_id = $1 AND source = $2 AND source_epoch = $3 AND source_seq >= $4 \
                     AND status = 'active'",
                    &[&run_id, &source, &epoch, &from_seq, &reason],
                )
                .await
                .map_err(database)
        })
        .await
    }

    /// Retires the events committed after `revision` (a development rewind).
    pub async fn retire_revisions_after(
        &self,
        run_id: &str,
        revision: i64,
        reason: &str,
    ) -> Result<u64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            client
                .execute(
                    "UPDATE df_story.story_memory SET status = 'superseded', retired_reason = $3 \
                     WHERE run_id = $1 AND game_revision > $2 AND status = 'active'",
                    &[&run_id, &revision, &reason],
                )
                .await
                .map_err(database)
        })
        .await
    }

    /// Drops the run's index: the events a canonical source can write again, or all of them, and
    /// with them every dossier built from them (and, for all of them, the recall records). The
    /// only deletion the table allows, done inside one maintenance transaction.
    pub async fn delete_run(
        &self,
        run_id: &str,
        rebuildable_only: bool,
    ) -> Result<Removed, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            transaction
                .batch_execute("SELECT set_config('df_story.maintenance', 'on', true)")
                .await
                .map_err(database)?;
            let dossiers = transaction
                .execute(
                    "DELETE FROM df_story.entity_dossiers WHERE run_id = $1",
                    &[&run_id],
                )
                .await
                .map_err(database)?;
            let recalls = if !rebuildable_only {
                transaction
                    .execute(
                        "DELETE FROM df_story.memory_recalls WHERE run_id = $1",
                        &[&run_id],
                    )
                    .await
                    .map_err(database)?
            } else {
                0
            };
            let events = transaction
                .execute(
                    "DELETE FROM df_story.story_memory \
                     WHERE run_id = $1 AND (NOT $2 OR rebuildable)",
                    &[&run_id, &rebuildable_only],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(Removed {
                events,
                recalls,
                dossiers,
            })
        })
        .await
    }

    /// Erases one hero's own words: their speech, their private clues and the grievances recorded
    /// from what they said. The rows stay as redacted places in the record; the text, the vector
    /// and the full-text entry go, and so do every dossier and recall record derived from them.
    pub async fn erase_hero(&self, run_id: &str, hero: &str) -> Result<Removed, StoryMemoryError> {
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            transaction
                .batch_execute("SELECT set_config('df_story.maintenance', 'on', true)")
                .await
                .map_err(database)?;
            let clear_vector = if self.vector {
                ", embedding = NULL, embedding_model = NULL, embedded_at = NULL"
            } else {
                ""
            };
            let sql = format!(
                "UPDATE df_story.story_memory SET body = '{ERASED_TEXT}', \
                 body_digest = sha256(convert_to('{ERASED_TEXT}', 'UTF8')), status = 'superseded', \
                 retired_reason = 'erased'{clear_vector} \
                 WHERE run_id = $1 AND retired_reason IS DISTINCT FROM 'erased' \
                 AND ((kind IN ('hero_speech', 'grievance_attitude') AND $2::text = ANY(hero_ids)) \
                      OR private_to = $2::text) RETURNING event_id"
            );
            let rows = transaction
                .query(&sql, &[&run_id, &hero])
                .await
                .map_err(database)?;
            let ids: Vec<i64> = rows
                .iter()
                .map(|row| row.try_get(0).map_err(database))
                .collect::<Result<_, _>>()?;
            let mut removed = Removed {
                events: ids.len() as u64,
                ..Removed::default()
            };
            removed.dossiers = transaction
                .execute(
                    "DELETE FROM df_story.entity_dossiers \
                     WHERE run_id = $1 AND covered_ids && $2::bigint[]",
                    &[&run_id, &ids],
                )
                .await
                .map_err(database)?;
            removed.recalls = transaction
                .execute(
                    "DELETE FROM df_story.memory_recalls WHERE run_id = $1 AND \
                     (pinned_ids && $2::bigint[] OR related_ids && $2::bigint[] \
                      OR speaker = $3::text OR addressee = $3::text \
                      OR audience = 'member:' || $3::text)",
                    &[&run_id, &ids, &hero],
                )
                .await
                .map_err(database)?;
            transaction.commit().await.map_err(database)?;
            Ok(removed)
        })
        .await
    }

    /// Records one recall; returns its id.
    pub async fn log_recall(&self, record: &RecallRecord) -> Result<i64, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let query = match record.query_text.char_indices().nth(600) {
                Some((byte_index, _)) => &record.query_text[..byte_index],
                None => record.query_text.as_str(),
            };
            let row = client
                .query_one(
                    "INSERT INTO df_story.memory_recalls \
                     (run_id, purpose, scene, speaker, addressee, audience, query_text, mode, \
                      embedding_model, query_vector_digest, pinned_ids, related_ids, scores, \
                      pack_text) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
                     RETURNING recall_id",
                    &[
                        &record.run_id,
                        &record.purpose,
                        &record.scene,
                        &record.speaker,
                        &record.addressee,
                        &record.audience,
                        &query,
                        &record.mode,
                        &record.embedding_model,
                        &record.query_vector_digest,
                        &record.pinned_ids,
                        &record.related_ids,
                        &record.scores,
                        &record.pack_text,
                    ],
                )
                .await
                .map_err(database)?;
            row.try_get(0).map_err(database)
        })
        .await
    }

    pub async fn put_dossier(
        &self,
        run_id: &str,
        dossier: &DossierRow,
    ) -> Result<(), StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            client
                .execute(
                    "INSERT INTO df_story.entity_dossiers \
                     (run_id, entity_id, audience, event_set_hash, covered_ids, summary, writer) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) \
                     ON CONFLICT (run_id, entity_id, audience) DO UPDATE SET \
                     event_set_hash = EXCLUDED.event_set_hash, covered_ids = EXCLUDED.covered_ids, \
                     summary = EXCLUDED.summary, writer = EXCLUDED.writer, \
                     created_at = clock_timestamp()",
                    &[
                        &run_id,
                        &dossier.entity_id,
                        &dossier.audience,
                        &dossier.event_set_hash,
                        &dossier.covered_ids,
                        &dossier.summary,
                        &dossier.writer,
                    ],
                )
                .await
                .map_err(database)?;
            Ok(())
        })
        .await
    }
}
