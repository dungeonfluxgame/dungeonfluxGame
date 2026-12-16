//! Turn-by-turn [`CampaignSpineDelta`] application, Anti-Retcon Guard enforcement,
//! arc archival, dead-NPC contradiction detection, and bounded chronicle/ledger eviction.

use std::collections::BTreeMap;

use crate::speech::Speech;

use super::clock::WorldTimestamp;
use super::text_util::{trimmed_non_empty, truncate_chars, truncate_opt};
use super::types::{
    ActionOutcome, ActionRecord, ActionRecordDraft, ActionTag, CampaignSpine, CampaignSpineDelta,
    GuardedNpcTransition, HeroLedgerEntry, HeroLedgerUpdate, MAXIMUM_ANTAGONIST_CLOCK,
    MAXIMUM_CANON_SUMMARY_CHARS, MAXIMUM_NPC_CANON, MilestoneUpdate, NpcCanonEntry, NpcCanonStatus,
    NpcCanonUpdate, SpineUpdateReport, StorySpineState,
};

/// Maximum durable deeds persisted per seated hero.
const MAXIMUM_HERO_DEEDS: usize = 12;
/// Maximum promises/debts persisted per hero or NPC.
const MAXIMUM_PROMISES_PER_CHAR: usize = 6;
/// Maximum reputation tags persisted per hero.
const MAXIMUM_REPUTATION_TAGS: usize = 8;
/// Maximum durable entries persisted in `ActionChronicle`.
pub(in crate::narrative) const MAXIMUM_ACTION_CHRONICLE: usize = 256;

impl StorySpineState {
    /// Archives the finished arc into pinned chronicle summaries, preserves `world_clock` and
    /// `characters` (allies, enemies, promises, deeds), and returns the next arc number.
    pub(crate) fn archive_completed_arc(&mut self, current_turn: u64) -> u16 {
        let finished_arc = self.spine.arc_number.max(1);
        let summary = format!(
            "Arc {finished_arc} ({}) resolved: {} — antagonist {} ({}).",
            self.spine.campaign_title,
            truncate_chars(&self.spine.central_mystery, 60),
            self.spine.antagonist.name,
            self.spine.antagonist.status.key()
        );
        push_action_record(
            &mut self.action_chronicle,
            ActionRecord {
                turn: current_turn,
                world_time: self.world_clock.timestamp(),
                place_id: String::new(),
                place_name: self.spine.campaign_title.clone(),
                actors: self
                    .characters
                    .heroes
                    .values()
                    .map(|hero| hero.name.clone())
                    .filter(|name| !name.is_empty())
                    .collect(),
                summary: truncate_chars(&summary, MAXIMUM_CANON_SUMMARY_CHARS),
                outcome: ActionOutcome::Success,
                tags: vec![ActionTag::Milestone],
                pinned: true,
            },
        );
        self.spine.epilogue_turns = 0;
        finished_arc.saturating_add(1)
    }

    /// Detects if any live `scene_npcs` name matches an NPC whose canonical status is `Dead`
    /// without an explicit `NpcCanonUpdate` transition carrying a non-empty `transition_reason`.
    #[must_use]
    pub(crate) fn detect_dead_npc_contradiction<'a>(
        &self,
        live_npc_names: &'a [String],
        delta: Option<&CampaignSpineDelta>,
    ) -> Option<&'a str> {
        for name in live_npc_names {
            let Some(canon) = self
                .characters
                .npcs
                .iter()
                .find(|entry| entry.matches_name(name))
            else {
                continue;
            };
            if canon.status != NpcCanonStatus::Dead {
                continue;
            }
            let justified = delta.is_some_and(|d| {
                d.npc_updates.iter().any(|update| {
                    (canon.matches_name(&update.name)
                        || update
                            .replaces_name
                            .as_deref()
                            .is_some_and(|old| canon.matches_name(old)))
                        && update.status != NpcCanonStatus::Dead
                        && update
                            .transition_reason
                            .as_deref()
                            .is_some_and(|reason| !reason.trim().is_empty())
                })
            });
            if !justified {
                return Some(name.as_str());
            }
        }
        None
    }
}

/// Applies a validated [`CampaignSpineDelta`] to `state`, enforcing the Anti-Retcon Guard on
/// protected NPC status transitions (`Rescued -> Captured`, `Dead -> Alive`), bounded caps, and
/// pinned chronicle preservation.
pub(crate) fn apply_spine_turn_updates(
    state: &mut StorySpineState,
    delta: &CampaignSpineDelta,
    turn_number: u64,
    place_id: &str,
    place_name: &str,
    hero_names_by_seat: &BTreeMap<u64, String>,
) -> SpineUpdateReport {
    let mut report = SpineUpdateReport {
        world_move_injected: delta.world_move_injected,
        ..SpineUpdateReport::default()
    };
    let ts = state.world_clock.timestamp();

    if let Some(phase) = delta.act_phase {
        state.spine.advance_phase(phase);
    }
    if delta.antagonist_clock_delta != 0 {
        let next = i16::from(state.spine.antagonist.clock_progress)
            + i16::from(delta.antagonist_clock_delta.clamp(-1, 1));
        state.spine.antagonist.clock_progress =
            u8::try_from(next.clamp(0, i16::from(MAXIMUM_ANTAGONIST_CLOCK))).unwrap_or(0);
    }

    report.milestones_changed =
        apply_milestone_updates(&mut state.spine, &delta.milestone_updates, turn_number, ts);
    if state.spine.is_in_settled_resolution() {
        state.spine.epilogue_turns = state.spine.epilogue_turns.saturating_add(1);
    }

    for update in &delta.npc_updates {
        apply_npc_canon_update(
            state,
            update,
            turn_number,
            ts,
            place_id,
            place_name,
            &mut report,
        );
    }

    for update in &delta.hero_updates {
        if let Some(hero_name) = hero_names_by_seat.get(&update.seat)
            && apply_hero_ledger_update(
                &mut state.characters.heroes,
                update,
                hero_name,
                turn_number,
            )
        {
            report.hero_updates_applied += 1;
        }
    }

    if let Some(draft) = &delta.action_record {
        report.action_logged = log_action_draft(
            &mut state.action_chronicle,
            draft,
            turn_number,
            ts,
            place_id,
            place_name,
        );
    }

    report
}

/// Applies milestone status transitions, stamping completion turn/time when settled.
fn apply_milestone_updates(
    spine: &mut CampaignSpine,
    updates: &[MilestoneUpdate],
    turn_number: u64,
    ts: WorldTimestamp,
) -> usize {
    let mut changed = 0_usize;
    for update in updates {
        let target_id = update.id.trim();
        if target_id.is_empty() {
            continue;
        }
        if let Some(milestone) = spine
            .milestones
            .iter_mut()
            .find(|m| m.id.eq_ignore_ascii_case(target_id))
            && milestone.status != update.status
        {
            milestone.status = update.status;
            if update.status.is_settled() {
                milestone.completed_turn = Some(turn_number);
                milestone.completed_time = Some(ts);
            }
            changed += 1;
        }
    }
    changed
}

/// Whether transitioning an NPC from `from` to `to` requires an explicit `transition_reason`
/// under the Anti-Retcon Guard.
#[must_use]
const fn requires_anti_retcon_guard(from: NpcCanonStatus, to: NpcCanonStatus) -> bool {
    matches!(
        (from, to),
        (NpcCanonStatus::Rescued, NpcCanonStatus::Captured)
            | (NpcCanonStatus::Dead, NpcCanonStatus::Alive)
            | (NpcCanonStatus::Dead, NpcCanonStatus::Rescued)
            | (NpcCanonStatus::Dead, NpcCanonStatus::Hostile)
    )
}

/// Merges one [`NpcCanonUpdate`] into `state.characters.npcs`, enforcing the Anti-Retcon Guard.
fn apply_npc_canon_update(
    state: &mut StorySpineState,
    update: &NpcCanonUpdate,
    turn_number: u64,
    ts: WorldTimestamp,
    place_id: &str,
    place_name: &str,
    report: &mut SpineUpdateReport,
) {
    let trimmed_name = update.name.trim();
    if trimmed_name.is_empty() {
        return;
    }
    let Some(new_slug) = Speech::npc_voice_slug(trimmed_name) else {
        return;
    };
    let replaces = trimmed_non_empty(update.replaces_name.as_deref())
        .filter(|old| !old.eq_ignore_ascii_case(trimmed_name));
    let existing_index = state.characters.npcs.iter().position(|entry| {
        entry.matches_name(trimmed_name) || replaces.is_some_and(|old| entry.matches_name(old))
    });
    let seen_place = trimmed_non_empty(Some(&update.last_seen_place)).unwrap_or(place_name.trim());
    let transition_reason = trimmed_non_empty(update.transition_reason.as_deref());

    if let Some(idx) = existing_index {
        let entry = &mut state.characters.npcs[idx];
        if let Some(old_name) = replaces {
            if !entry.name.eq_ignore_ascii_case(trimmed_name) {
                push_unique_bounded(&mut entry.aliases, &entry.name, 6);
            }
            push_unique_bounded(&mut entry.aliases, old_name, 6);
            entry.name = trimmed_name.to_owned();
            entry.slug = new_slug;
        }
        if requires_anti_retcon_guard(entry.status, update.status) {
            if let Some(reason) = transition_reason {
                let from = entry.status;
                entry.status = update.status;
                report.guarded_transitions.push(GuardedNpcTransition {
                    name: entry.name.clone(),
                    from,
                    to: update.status,
                    reason: Some(reason.to_owned()),
                    accepted: true,
                });
                push_action_record(
                    &mut state.action_chronicle,
                    ActionRecord {
                        turn: turn_number,
                        world_time: ts,
                        place_id: place_id.to_owned(),
                        place_name: seen_place.to_owned(),
                        actors: vec![entry.name.clone()],
                        summary: truncate_chars(
                            &format!(
                                "{} status changed {} -> {}: {reason}",
                                entry.name,
                                from.key(),
                                update.status.key()
                            ),
                            MAXIMUM_CANON_SUMMARY_CHARS,
                        ),
                        outcome: ActionOutcome::Mixed,
                        tags: vec![ActionTag::VillainMove],
                        pinned: true,
                    },
                );
            } else {
                // Anti-Retcon Guard: reject unexplained Rescued->Captured / Dead->Alive.
                report.guarded_transitions.push(GuardedNpcTransition {
                    name: entry.name.clone(),
                    from: entry.status,
                    to: update.status,
                    reason: None,
                    accepted: false,
                });
            }
        } else {
            entry.status = update.status;
        }

        if let Some(role) = trimmed_non_empty(update.role.as_deref()) {
            entry.role = truncate_chars(role, 64);
        }
        entry.last_seen_place_id = place_id.to_owned();
        entry.last_seen_place_name = truncate_chars(seen_place, 64);
        entry.last_seen_time = ts;
        entry.attitude_toward_party = update.attitude_toward_party;
        if let Some(promise) = trimmed_non_empty(update.add_promise_or_debt.as_deref()) {
            push_unique_bounded(
                &mut entry.promises_or_debts,
                &truncate_chars(promise, MAXIMUM_CANON_SUMMARY_CHARS),
                MAXIMUM_PROMISES_PER_CHAR,
            );
        }
        if let Some(deed) = trimmed_non_empty(update.add_deed.as_deref()) {
            push_unique_bounded(
                &mut entry.notable_deeds,
                &truncate_chars(deed, MAXIMUM_CANON_SUMMARY_CHARS),
                MAXIMUM_PROMISES_PER_CHAR,
            );
        }
        if !update.key_fact.trim().is_empty() {
            entry.key_fact = truncate_chars(update.key_fact.trim(), MAXIMUM_CANON_SUMMARY_CHARS);
        }
        entry.last_updated_turn = turn_number;
    } else {
        let promises = truncate_opt(
            update.add_promise_or_debt.as_deref(),
            MAXIMUM_CANON_SUMMARY_CHARS,
        )
        .into_iter()
        .collect();
        let deeds = truncate_opt(update.add_deed.as_deref(), MAXIMUM_CANON_SUMMARY_CHARS)
            .into_iter()
            .collect();
        state.characters.npcs.push(NpcCanonEntry {
            slug: new_slug,
            name: trimmed_name.to_owned(),
            aliases: replaces.map(|old| vec![old.to_owned()]).unwrap_or_default(),
            role: truncate_opt(update.role.as_deref(), 64).unwrap_or_default(),
            status: update.status,
            last_seen_place_id: place_id.to_owned(),
            last_seen_place_name: truncate_chars(seen_place, 64),
            last_seen_time: ts,
            attitude_toward_party: update.attitude_toward_party,
            promises_or_debts: promises,
            notable_deeds: deeds,
            key_fact: truncate_chars(update.key_fact.trim(), MAXIMUM_CANON_SUMMARY_CHARS),
            last_updated_turn: turn_number,
        });
        enforce_npc_canon_cap(&mut state.characters.npcs);
    }
    report.npc_updates_applied += 1;
}

/// Applies one seated hero deed/promise/reputation delta, returning `true` when modified.
fn apply_hero_ledger_update(
    heroes: &mut BTreeMap<u64, HeroLedgerEntry>,
    update: &HeroLedgerUpdate,
    hero_name: &str,
    turn_number: u64,
) -> bool {
    let entry = heroes
        .entry(update.seat)
        .or_insert_with(|| HeroLedgerEntry {
            seat: update.seat,
            name: hero_name.to_owned(),
            ..HeroLedgerEntry::default()
        });
    entry.name = hero_name.to_owned();
    let mut touched = false;
    if let Some(deed) = trimmed_non_empty(update.add_deed.as_deref()) {
        push_unique_bounded(
            &mut entry.notable_deeds,
            &truncate_chars(deed, MAXIMUM_CANON_SUMMARY_CHARS),
            MAXIMUM_HERO_DEEDS,
        );
        touched = true;
    }
    if let Some(promise) = trimmed_non_empty(update.add_promise_or_debt.as_deref()) {
        push_unique_bounded(
            &mut entry.promises_or_debts,
            &truncate_chars(promise, MAXIMUM_CANON_SUMMARY_CHARS),
            MAXIMUM_PROMISES_PER_CHAR,
        );
        touched = true;
    }
    if let Some(tag) = trimmed_non_empty(update.add_reputation_tag.as_deref()) {
        push_unique_bounded(
            &mut entry.reputation_tags,
            &truncate_chars(tag, 48),
            MAXIMUM_REPUTATION_TAGS,
        );
        touched = true;
    }
    if touched {
        entry.last_updated_turn = turn_number;
    }
    touched
}

/// Appends one validated [`ActionRecordDraft`] to `chronicle`, returning `true` when logged.
fn log_action_draft(
    chronicle: &mut Vec<ActionRecord>,
    draft: &ActionRecordDraft,
    turn_number: u64,
    ts: WorldTimestamp,
    place_id: &str,
    place_name: &str,
) -> bool {
    let summary = truncate_chars(draft.summary.trim(), MAXIMUM_CANON_SUMMARY_CHARS);
    if summary.is_empty() {
        return false;
    }
    let pinned = draft.pinned || draft.tags.iter().any(|tag| tag.auto_pins());
    push_action_record(
        chronicle,
        ActionRecord {
            turn: turn_number,
            world_time: ts,
            place_id: place_id.to_owned(),
            place_name: truncate_chars(place_name.trim(), 64),
            actors: draft
                .actors
                .iter()
                .map(|actor| actor.trim())
                .filter(|actor| !actor.is_empty())
                .take(8)
                .map(str::to_owned)
                .collect(),
            summary,
            outcome: draft.outcome,
            tags: draft.tags.clone(),
            pinned,
        },
    );
    true
}

/// Appends `record` to `chronicle`, evicting the oldest non-pinned record when exceeding
/// [`MAXIMUM_ACTION_CHRONICLE`] so pinned milestones, rescues, deaths, and villain moves survive.
pub(crate) fn push_action_record(chronicle: &mut Vec<ActionRecord>, record: ActionRecord) {
    chronicle.push(record);
    while chronicle.len() > MAXIMUM_ACTION_CHRONICLE {
        if let Some(pos) = chronicle.iter().position(|entry| !entry.pinned) {
            chronicle.remove(pos);
        } else {
            chronicle.remove(0);
        }
    }
}

/// Evicts the oldest low-priority NPC entry when `npcs` exceeds [`MAXIMUM_NPC_CANON`].
pub(super) fn enforce_npc_canon_cap(npcs: &mut Vec<NpcCanonEntry>) {
    while npcs.len() > MAXIMUM_NPC_CANON {
        let evict_idx = npcs
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                !entry.status.is_high_priority() && entry.promises_or_debts.is_empty()
            })
            .min_by_key(|(_, entry)| entry.last_updated_turn)
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        npcs.remove(evict_idx);
    }
}

fn push_unique_bounded(list: &mut Vec<String>, item: &str, maximum: usize) {
    let trimmed = item.trim();
    if trimmed.is_empty()
        || list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        return;
    }
    list.push(trimmed.to_owned());
    while list.len() > maximum {
        list.remove(0);
    }
}
