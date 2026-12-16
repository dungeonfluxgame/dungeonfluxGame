//! Timed spell duration tracking and narrative inventory mutations for the Storyteller turn loop.

use crate::creation::timed_spell_duration_minutes;
use crate::state::AppState;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

use super::DmLoopState;
use super::facts::PartyHeroSnapshot;
use super::schema::NarrativeInventoryChange;

/// One active (or recently expired) timed narrative spell tracked against `world_clock`
/// (`V-STATE02`, e.g. `Disguise Self` = 60 minutes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::narrative) struct ActiveTimedSpell {
    pub(in crate::narrative) spell_id: String,
    pub(in crate::narrative) spell_name: String,
    pub(in crate::narrative) caster_name: String,
    pub(in crate::narrative) caster_seat: u64,
    pub(in crate::narrative) cast_at_world_min: u64,
    pub(in crate::narrative) duration_minutes: u32,
    pub(in crate::narrative) expired: bool,
}

impl ActiveTimedSpell {
    pub(in crate::narrative) fn expires_at_world_min(&self) -> u64 {
        self.cast_at_world_min
            .saturating_add(u64::from(self.duration_minutes))
    }
}

/// Maximum number of active/recently expired timed spells retained in `DmLoopState`.
const MAXIMUM_ACTIVE_TIMED_SPELLS: usize = 16;
/// In-game minutes an expired timed spell remains visible in `EXPIRED_SPELLS` before pruning.
const EXPIRED_SPELL_RETENTION_MINUTES: u64 = 60;

/// Registers a cast spell in `state.active_timed_spells` if it has a finite SRD 5.2.1 timed
/// duration (`V-STATE02`, e.g. `Disguise Self` = 60 min). Re-casting the same spell refreshes
/// its timer.
pub(in crate::narrative) fn record_active_timed_spell(
    app: &AppState,
    state: &mut DmLoopState,
    caster_seat: u64,
    caster_name: &str,
    spell_id_or_name: &str,
    current_world_min: u64,
) {
    let Some((spell_name, duration_minutes)) = timed_spell_duration_minutes(spell_id_or_name)
    else {
        return;
    };
    let normalized_id = spell_id_or_name
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '_'], "-");
    state.active_timed_spells.retain(|entry| {
        !(entry.caster_seat == caster_seat
            && (entry.spell_id.eq_ignore_ascii_case(&normalized_id)
                || entry.spell_name.eq_ignore_ascii_case(&spell_name)))
    });
    let spell = ActiveTimedSpell {
        spell_id: normalized_id,
        spell_name: spell_name.clone(),
        caster_name: caster_name.trim().to_owned(),
        caster_seat,
        cast_at_world_min: current_world_min,
        duration_minutes,
        expired: false,
    };
    let expires_at = spell.expires_at_world_min();
    state.active_timed_spells.push(spell);
    if state.active_timed_spells.len() > MAXIMUM_ACTIVE_TIMED_SPELLS {
        let excess = state.active_timed_spells.len() - MAXIMUM_ACTIVE_TIMED_SPELLS;
        state.active_timed_spells.drain(..excess);
    }
    app.record_line_and_echo(format!(
        "NARRATIVE timed_spell_started caster={:?} seat={} spell={:?} duration_min={} \
         cast_at_min={} expires_at_min={}",
        caster_name.trim(),
        caster_seat,
        spell_name,
        duration_minutes,
        current_world_min,
        expires_at,
    ));
}

/// Advances timed narrative spells against `current_world_min`, marking any spell whose
/// `cast_at_world_min + duration_minutes <= current_world_min` as expired and pruning stale
/// expired entries older than [`EXPIRED_SPELL_RETENTION_MINUTES`] (`V-STATE02`).
pub(in crate::narrative) fn expire_timed_spells_against_clock(
    app: &AppState,
    state: &mut DmLoopState,
    current_world_min: u64,
) {
    for spell in &mut state.active_timed_spells {
        if !spell.expired && current_world_min >= spell.expires_at_world_min() {
            spell.expired = true;
            app.record_line_and_echo(format!(
                "NARRATIVE timed_spell_expired caster={:?} seat={} spell={:?} \
                 cast_at_min={} duration_min={} now_min={}",
                spell.caster_name,
                spell.caster_seat,
                spell.spell_name,
                spell.cast_at_world_min,
                spell.duration_minutes,
                current_world_min,
            ));
        }
    }
    state.active_timed_spells.retain(|spell| {
        !spell.expired
            || current_world_min.saturating_sub(spell.expires_at_world_min())
                <= EXPIRED_SPELL_RETENTION_MINUTES
    });
}

/// Injects concise `"ACTIVE_SPELLS"` and `"EXPIRED_SPELLS"` arrays into Pass 1 or Pass 2 facts
/// JSON so the Storyteller and NPCs stay synchronized with timed spell expirations (`V-STATE02`).
pub(in crate::narrative) fn attach_timed_spell_facts(
    facts: &mut Value,
    spells: &[ActiveTimedSpell],
    current_world_min: Option<u64>,
) {
    let Some(obj) = facts.as_object_mut() else {
        return;
    };
    let mut active: Vec<Value> = Vec::new();
    let mut expired: Vec<Value> = Vec::new();
    for spell in spells {
        let expires_at = spell.expires_at_world_min();
        let is_expired = spell.expired || current_world_min.is_some_and(|now| now >= expires_at);
        if is_expired {
            expired.push(json!({
                "spell": spell.spell_name,
                "caster": spell.caster_name,
                "cast_at_world_min": spell.cast_at_world_min,
                "duration_minutes": spell.duration_minutes,
                "expired_at_world_min": expires_at,
                "notice": format!("{}'s {} has worn off and expired.", spell.caster_name, spell.spell_name),
            }));
        } else {
            let remaining = current_world_min.map(|now| expires_at.saturating_sub(now));
            active.push(json!({
                "spell": spell.spell_name,
                "caster": spell.caster_name,
                "cast_at_world_min": spell.cast_at_world_min,
                "duration_minutes": spell.duration_minutes,
                "remaining_minutes": remaining,
            }));
        }
    }
    obj.insert("ACTIVE_SPELLS".to_owned(), Value::Array(active));
    obj.insert("EXPIRED_SPELLS".to_owned(), Value::Array(expired));
}

/// Applies Storyteller-emitted `inventory_changes` to each named hero's authoritative `WorldBook`
/// inventory & coin purse (`V-STATE01`), clamping coins at >= 0 and logging `NARRATIVE
/// inventory_applied`.
pub(super) async fn apply_narrative_inventory_changes(
    app: &Arc<AppState>,
    party: &[PartyHeroSnapshot],
    changes: &[NarrativeInventoryChange],
) {
    if changes.is_empty() {
        return;
    }
    let seat_owners: BTreeMap<u64, String> = match app.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .map(|record| {
                let owner = record.persona.clone().unwrap_or_else(|| {
                    record.hero.map_or_else(
                        || format!("seat-{}", record.seat),
                        |hero_id| format!("hero-{hero_id}"),
                    )
                });
                (record.seat, owner)
            })
            .collect(),
        Err(_) => BTreeMap::new(),
    };

    for change in changes {
        let target_name = change.hero_name.trim();
        if target_name.is_empty() {
            continue;
        }
        if change.coin_delta_cp == 0
            && change.add_items.is_empty()
            && change.remove_items.is_empty()
        {
            continue;
        }
        let matched_hero = party
            .iter()
            .find(|hero| hero.name.eq_ignore_ascii_case(target_name))
            .or_else(|| {
                let lower = target_name.to_ascii_lowercase();
                let mut partials = party.iter().filter(|hero| {
                    let hero_lower = hero.name.to_ascii_lowercase();
                    hero_lower.starts_with(&lower) || lower.starts_with(&hero_lower)
                });
                let first = partials.next()?;
                if partials.next().is_none() {
                    Some(first)
                } else {
                    None
                }
            });
        let Some(hero) = matched_hero else {
            app.record_line(format!(
                "NARRATIVE inventory_skipped reason=unknown_hero hero={target_name:?}"
            ));
            continue;
        };
        let Some(owner) = seat_owners.get(&hero.seat) else {
            app.record_line(format!(
                "NARRATIVE inventory_skipped reason=missing_owner hero={:?} seat={}",
                hero.name, hero.seat
            ));
            continue;
        };
        let add_items: Vec<(String, u64)> = change
            .add_items
            .iter()
            .filter(|item| item.qty > 0 && !item.name.trim().is_empty())
            .map(|item| (item.name.trim().to_owned(), u64::from(item.qty)))
            .collect();
        let remove_items: Vec<(String, u64)> = change
            .remove_items
            .iter()
            .filter(|item| item.qty > 0 && !item.name.trim().is_empty())
            .map(|item| (item.name.trim().to_owned(), u64::from(item.qty)))
            .collect();
        match crate::world::inventory::apply_narrative_delta(
            app,
            owner,
            change.coin_delta_cp,
            add_items,
            remove_items,
        )
        .await
        {
            Ok(applied) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE inventory_applied hero={:?} owner={} coin_delta_cp={} \
                     purse_cp={}->{} added={} removed={}",
                    hero.name,
                    owner,
                    change.coin_delta_cp,
                    applied.before_cp,
                    applied.after_cp,
                    applied.added_items,
                    applied.removed_items,
                ));
            }
            Err(error) => {
                app.record_line(format!(
                    "NARRATIVE inventory_failed hero={:?} owner={} error={}",
                    hero.name,
                    owner,
                    error.key()
                ));
            }
        }
    }
}
