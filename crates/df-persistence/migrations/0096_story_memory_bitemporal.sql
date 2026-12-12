-- Bi-temporal fact metadata and witness-scoped epistemic pre-filtering for df_story.story_memory.
-- Applied idempotently after 0003_story_memory.sql without modifying earlier migrations.

ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS witness_entity_ids TEXT[] NOT NULL DEFAULT '{}';
ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS valid_from_world_min BIGINT NOT NULL DEFAULT 0;
ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS valid_until_world_min BIGINT;
ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS salience SMALLINT NOT NULL DEFAULT 3
        CHECK (salience BETWEEN 1 AND 5);
ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS fact_kind TEXT;
ALTER TABLE df_story.story_memory
    ADD COLUMN IF NOT EXISTS reveal_conditions TEXT;

CREATE INDEX IF NOT EXISTS story_memory_witness_idx
    ON df_story.story_memory USING gin (witness_entity_ids);
CREATE INDEX IF NOT EXISTS story_memory_active_world_idx
    ON df_story.story_memory (run_id, valid_from_world_min DESC)
    WHERE status = 'active' AND valid_until_world_min IS NULL;
