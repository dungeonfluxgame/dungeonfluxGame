//! Deterministic Pass-1/Pass-2 prompt relevance selectors and JSON/line projections for
//! `CharacterLedger` and `ActionChronicle`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::types::{ActionRecord, NpcCanonEntry, StorySpineState};

/// Maximum relevant action-history lines injected into a single Storyteller turn.
const MAXIMUM_PROMPT_ACTIONS: usize = 14;
/// Maximum relevant NPC canon entries injected into a single Storyteller turn.
const MAXIMUM_PROMPT_NPCS: usize = 12;
/// Maximum past participated action summaries injected into an NPC's epistemic Pass-2 facts.
pub(crate) const MAXIMUM_NPC_MEMORY_ACTIONS: usize = 3;
/// Maximum hero deeds projected onto each `party[]` entry per turn.
pub(crate) const MAXIMUM_PROMPT_HERO_DEEDS: usize = 6;

/// Deterministic NPC canon relevance selector (zero extra LLM calls, zero keyword matching):
/// Priority 1: present in `present_npc_names` or `last_seen_place_id == current_place_id`.
/// Priority 2: high-priority status (`Rescued`/`Captured`/`Dead`/`Hostile`/`Missing`) or active
/// promises/debts (anti-retcon protection).
/// Priority 3: most recently updated (`last_updated_turn` descending).
#[must_use]
pub(crate) fn select_relevant_npcs<'a>(
    npcs: &'a [NpcCanonEntry],
    current_place_id: &str,
    present_npc_names: &[String],
    limit: usize,
) -> Vec<&'a NpcCanonEntry> {
    if limit == 0 || npcs.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, u64, usize, &'a NpcCanonEntry)> = npcs
        .iter()
        .enumerate()
        .map(|(idx, npc)| {
            let is_present = present_npc_names.iter().any(|name| npc.matches_name(name))
                || (!current_place_id.is_empty()
                    && npc
                        .last_seen_place_id
                        .eq_ignore_ascii_case(current_place_id));
            let tier = if is_present {
                0
            } else if npc.status.is_high_priority() || !npc.promises_or_debts.is_empty() {
                1
            } else {
                2
            };
            (tier, npc.last_updated_turn, idx, npc)
        })
        .collect();
    ranked.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, _, npc)| npc)
        .collect()
}

/// Deterministic ActionChronicle relevance selector (zero extra LLM calls):
/// Union (deduplicated by chronicle index, sorted chronologically oldest -> newest):
/// - up to 6 `pinned == true` records (most recent pinned survive forever)
/// - up to 4 most recent records at `current_place_id`
/// - up to 4 most recent records involving any actor in `present_npc_names`
/// - fill remaining slots up to `limit` with most recent records.
#[must_use]
pub(crate) fn select_relevant_actions<'a>(
    chronicle: &'a [ActionRecord],
    current_place_id: &str,
    present_npc_names: &[String],
    limit: usize,
) -> Vec<&'a ActionRecord> {
    if limit == 0 || chronicle.is_empty() {
        return Vec::new();
    }
    let mut selected_indices: BTreeSet<usize> = BTreeSet::new();

    // Up to 6 pinned records (preferring most recent pinned if > 6 exist).
    for (idx, record) in chronicle.iter().enumerate().rev() {
        if selected_indices.len() >= 6.min(limit) {
            break;
        }
        if record.pinned {
            selected_indices.insert(idx);
        }
    }

    // Up to 4 most recent records at current_place_id.
    if !current_place_id.is_empty() {
        let mut added_place = 0_usize;
        for (idx, record) in chronicle.iter().enumerate().rev() {
            if added_place >= 4 || selected_indices.len() >= limit {
                break;
            }
            if !selected_indices.contains(&idx)
                && record.place_id.eq_ignore_ascii_case(current_place_id)
            {
                selected_indices.insert(idx);
                added_place += 1;
            }
        }
    }

    // Up to 4 most recent records involving present NPCs.
    if !present_npc_names.is_empty() {
        let mut added_actor = 0_usize;
        for (idx, record) in chronicle.iter().enumerate().rev() {
            if added_actor >= 4 || selected_indices.len() >= limit {
                break;
            }
            if !selected_indices.contains(&idx)
                && present_npc_names
                    .iter()
                    .any(|npc| record.involves_actor(npc))
            {
                selected_indices.insert(idx);
                added_actor += 1;
            }
        }
    }

    // Fill remaining slots with most recent chronicle entries.
    for idx in (0..chronicle.len()).rev() {
        if selected_indices.len() >= limit {
            break;
        }
        selected_indices.insert(idx);
    }

    selected_indices
        .into_iter()
        .filter_map(|idx| chronicle.get(idx))
        .collect()
}

/// Strictly epistemic-safe NPC memory selector for Pass-2 (`ALPHA-069` compliant): returns up to
/// `limit` (default `3`) past `ActionRecord`s where `speaker_name` was an explicit participant in
/// `record.actors`, sorted chronologically. Never leaks events the NPC did not participate in!
#[must_use]
pub(crate) fn select_npc_participated_actions<'a>(
    chronicle: &'a [ActionRecord],
    speaker_name: &str,
    limit: usize,
) -> Vec<&'a ActionRecord> {
    if limit == 0 || speaker_name.trim().is_empty() {
        return Vec::new();
    }
    let mut matched: Vec<&'a ActionRecord> = chronicle
        .iter()
        .rev()
        .filter(|record| record.involves_actor(speaker_name))
        .take(limit)
        .collect();
    matched.reverse();
    matched
}

/// Builds the `character_ledger` JSON injected into Pass-1 `build_turn_facts`.
#[must_use]
pub(crate) fn build_character_ledger_json(
    state: &StorySpineState,
    current_place_id: &str,
    present_npc_names: &[String],
) -> Value {
    let selected = select_relevant_npcs(
        &state.characters.npcs,
        current_place_id,
        present_npc_names,
        MAXIMUM_PROMPT_NPCS,
    );
    let npc_canon: Vec<Value> = selected
        .into_iter()
        .map(|npc| {
            json!({
                "name": npc.name,
                "role": npc.role,
                "status": npc.status.key(),
                "last_seen_place": npc.last_seen_place_name,
                "last_seen_time": npc.last_seen_time.format_compact(),
                "attitude_toward_party": npc.attitude_toward_party.key(),
                "promises_or_debts": npc.promises_or_debts,
                "key_fact": npc.key_fact,
            })
        })
        .collect();
    json!({ "npc_canon": npc_canon })
}

/// Builds the `relevant_action_history` compact string array injected into Pass-1.
#[must_use]
pub(crate) fn build_action_history_lines(
    state: &StorySpineState,
    current_place_id: &str,
    present_npc_names: &[String],
) -> Vec<String> {
    select_relevant_actions(
        &state.action_chronicle,
        current_place_id,
        present_npc_names,
        MAXIMUM_PROMPT_ACTIONS,
    )
    .into_iter()
    .map(ActionRecord::format_prompt_line)
    .collect()
}
