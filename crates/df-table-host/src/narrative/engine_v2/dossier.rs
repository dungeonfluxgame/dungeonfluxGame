//! Rolling audience-isolated [`EntityDossier`] compaction and background scheduling.

use std::sync::Arc;

use tokio::task::JoinHandle;

use df_knowledge::memory::{
    CanonicalFact, EntityDossier, EntityKind, MemoryAudience, StoryMemoryStore, normalize_entity_id,
};

use super::state::{NarrativeV2Error, NarrativeV2State};
use crate::narrative::story_spine::truncate_chars;
use crate::state::AppState;

const MAXIMUM_DOSSIER_SUMMARY_CHARS: usize = 580;

/// Deterministically compacts rolling [`EntityDossier`] records for every entity exceeding
/// `v2.config.memory.dossier_threshold` new active facts, preserving audience isolation across
/// `dm`, `party`, `public`, and `npc:<id>` tiers.
pub fn compact_due_dossiers_deterministic(
    v2: &mut NarrativeV2State,
    current_turn: u32,
) -> Result<usize, NarrativeV2Error> {
    let threshold = v2.config.memory.dossier_threshold;
    let due_ids = v2.memory.entities_needing_dossier(threshold)?;
    if due_ids.is_empty() {
        return Ok(0);
    }

    let mut updated = 0_usize;
    let snapshot_graph = v2.memory.graph().clone();
    for entity_id in due_ids {
        let mut tiers: Vec<MemoryAudience> = vec![
            MemoryAudience::Dm,
            MemoryAudience::Party,
            MemoryAudience::Public,
        ];
        if let Some(card) = snapshot_graph.entity(&entity_id)
            && card.kind == EntityKind::Npc
        {
            tiers.push(MemoryAudience::Npc(card.id.clone()));
        }
        for audience in tiers {
            let mut matching: Vec<&CanonicalFact> = snapshot_graph
                .facts()
                .filter(|fact| {
                    fact.is_active()
                        && audience.allows(fact)
                        && (normalize_entity_id(&fact.subject_id)
                            == normalize_entity_id(&entity_id)
                            || fact.related_ids.iter().any(|rel| {
                                normalize_entity_id(rel) == normalize_entity_id(&entity_id)
                            }))
                })
                .collect();
            if matching.is_empty() {
                continue;
            }
            matching.sort_by(|left, right| {
                right
                    .salience
                    .cmp(&left.salience)
                    .then_with(|| right.created_turn.cmp(&left.created_turn))
                    .then_with(|| left.id.cmp(&right.id))
            });
            let covered_fact_count = u32::try_from(matching.len()).unwrap_or(u32::MAX);
            let event_set_hash = snapshot_graph.entity_event_set_hash(&entity_id, &audience);
            let tier_key = audience.dossier_tier();
            if snapshot_graph
                .dossier(&entity_id, &tier_key)
                .is_some_and(|existing| existing.event_set_hash == event_set_hash)
            {
                continue;
            }

            let mut summary = String::new();
            for fact in &matching {
                let piece = format!("[{}] {}", fact.kind.key(), fact.text.trim());
                if summary.chars().count() + piece.chars().count() + 3
                    > MAXIMUM_DOSSIER_SUMMARY_CHARS
                {
                    break;
                }
                if !summary.is_empty() {
                    summary.push_str(" | ");
                }
                summary.push_str(&piece);
            }
            if summary.is_empty()
                && let Some(first) = matching.first()
            {
                summary = truncate_chars(&first.text, MAXIMUM_DOSSIER_SUMMARY_CHARS);
            }

            v2.memory.upsert_dossier(EntityDossier {
                entity_id: entity_id.clone(),
                audience_tier: tier_key,
                event_set_hash,
                covered_fact_count,
                summary,
                updated_turn: current_turn,
            })?;
            updated += 1;
        }
    }
    Ok(updated)
}

/// Spawns a bounded background task that compacts any overdue rolling [`EntityDossier`] summaries.
pub fn spawn_dossier_compactor(app: Arc<AppState>, current_turn: u32) -> Option<JoinHandle<()>> {
    let needs_work = app.narrative().with_v2_ref(&app, |v2| {
        v2.memory
            .entities_needing_dossier(v2.config.memory.dossier_threshold)
            .map(|ids| !ids.is_empty())
            .unwrap_or(false)
    });
    if !needs_work {
        return None;
    }
    Some(tokio::spawn(async move {
        let count = app.narrative().with_v2_mut(&app, |v2| {
            compact_due_dossiers_deterministic(v2, current_turn).unwrap_or(0)
        });
        if count > 0 {
            app.record_line(format!(
                "NARRATIVE dossier_compacted turn={current_turn} count={count}"
            ));
        }
    }))
}
