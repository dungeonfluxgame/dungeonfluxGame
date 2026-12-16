//! Damage and rest executors, seat/hero/vitals resolution, outcome formatting, and audit logging.

use std::collections::BTreeSet;

use df_rules::hero::{HeroVitals, VitalsChange};
use df_table::identity::SeatId;

use super::NarrativeMagicOutcome;
use crate::creation::store;
use crate::creation::vitals::{apply_vitals, hero_vitals};
use crate::state::AppState;

pub(super) async fn execute_apply_damage(
    app: &AppState,
    target_seat: u64,
    amount: u16,
    reason: &str,
) -> NarrativeMagicOutcome {
    if amount == 0 {
        return refused_outcome(
            None,
            Some(target_seat),
            "zero_amount",
            "Damage amount must be at least 1.".to_owned(),
        );
    }
    let (target_hero, before) =
        match resolve_seat_and_vitals(app, target_seat, None, "unknown_target_hero").await {
            Ok(pair) => pair,
            Err(outcome) => return outcome,
        };
    let change = VitalsChange::Damage {
        amount: u32::from(amount),
    };
    let after = match apply_vitals(app, target_hero, change).await {
        Ok(after) => after,
        Err(error) => {
            return refused_outcome(
                None,
                Some(target_seat),
                error.key(),
                format!("Could not apply damage: {error}"),
            );
        }
    };
    let cause = reason.trim();
    let suffix = if cause.is_empty() {
        String::new()
    } else {
        format!(" ({cause})")
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!(
            "Seat {target_seat} took {amount} damage{suffix}; HP {}->{}/{}.",
            before.current_hp, after.current_hp, after.max_hp
        ),
        caster_seat: None,
        target_seat: Some(target_seat),
        hp_before: Some(saturating_u16(before.current_hp)),
        hp_after: Some(saturating_u16(after.current_hp)),
        max_hp: Some(saturating_u16(after.max_hp)),
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: None,
    }
}

pub(super) async fn execute_rest(
    app: &AppState,
    seats: &[u64],
    long_rest: bool,
) -> NarrativeMagicOutcome {
    let mut seen = BTreeSet::new();
    let unique_seats: Vec<u64> = seats
        .iter()
        .copied()
        .filter(|seat| seen.insert(*seat))
        .collect();
    if unique_seats.is_empty() {
        return refused_outcome(
            None,
            None,
            "no_seats",
            "Rest action listed no seats.".to_owned(),
        );
    }

    let label = if long_rest { "Long Rest" } else { "Short Rest" };
    let mut notes = Vec::new();
    let mut first_error: Option<(&'static str, String)> = None;
    let mut single_vitals: Option<(u64, HeroVitals, HeroVitals)> = None;
    let mut applied_count: usize = 0;

    for &seat in &unique_seats {
        let Some(hero_id) = resolve_seat_hero(app, seat).await else {
            first_error.get_or_insert(("unknown_hero", format!("Seat {seat} has no built hero.")));
            notes.push(format!("seat {seat}: skipped (no hero)"));
            continue;
        };
        let before = match hero_vitals(app, hero_id).await {
            Ok(Some(vitals)) => vitals,
            Ok(None) => {
                first_error.get_or_insert((
                    "unknown_hero",
                    format!("Hero {hero_id} has no live vitals."),
                ));
                notes.push(format!("seat {seat}: skipped (no vitals)"));
                continue;
            }
            Err(error) => {
                first_error.get_or_insert((error.key(), error.to_string()));
                notes.push(format!("seat {seat}: refused ({})", error.key()));
                continue;
            }
        };
        let change = if long_rest {
            VitalsChange::LongRest
        } else {
            VitalsChange::ShortRest
        };
        match apply_vitals(app, hero_id, change).await {
            Ok(after) => {
                applied_count += 1;
                notes.push(format_rest_seat_note(seat, &before, &after));
                if unique_seats.len() == 1 {
                    single_vitals = Some((seat, before, after));
                }
            }
            Err(error) => {
                first_error.get_or_insert((error.key(), error.to_string()));
                notes.push(format!("seat {seat}: refused ({})", error.key()));
            }
        }
    }

    if applied_count == 0 {
        let (reason, detail) =
            first_error.unwrap_or(("rest_refused", format!("{label} could not be applied.")));
        return refused_outcome(None, unique_seats.first().copied(), reason, detail);
    }

    let (target_seat, hp_before, hp_after, max_hp) = match single_vitals {
        Some((seat, before, after)) => (
            Some(seat),
            Some(saturating_u16(before.current_hp)),
            Some(saturating_u16(after.current_hp)),
            Some(saturating_u16(after.max_hp)),
        ),
        None => (None, None, None, None),
    };
    NarrativeMagicOutcome {
        applied: true,
        summary: format!("{label} completed: {}.", notes.join("; ")),
        caster_seat: None,
        target_seat,
        hp_before,
        hp_after,
        max_hp,
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: None,
    }
}

fn format_rest_seat_note(seat: u64, before: &HeroVitals, after: &HeroVitals) -> String {
    let slots_left: u8 = after.spell_slots.iter().map(|slot| slot.left).sum();
    let slots_max: u8 = after.spell_slots.iter().map(|slot| slot.maximum).sum();
    if slots_max > 0 {
        format!(
            "seat {seat}: HP {}->{}/{}, slots {slots_left}/{slots_max}",
            before.current_hp, after.current_hp, after.max_hp
        )
    } else {
        format!(
            "seat {seat}: HP {}->{}/{}",
            before.current_hp, after.current_hp, after.max_hp
        )
    }
}

pub(super) async fn resolve_seat_and_vitals(
    app: &AppState,
    seat: u64,
    caster_seat: Option<u64>,
    missing_reason: &'static str,
) -> Result<(u64, HeroVitals), NarrativeMagicOutcome> {
    let Some(hero_id) = resolve_seat_hero(app, seat).await else {
        return Err(refused_outcome(
            caster_seat,
            Some(seat),
            missing_reason,
            format!("Seat {seat} has no built hero."),
        ));
    };
    let vitals =
        load_vitals_or_refuse(app, hero_id, caster_seat, Some(seat), missing_reason).await?;
    Ok((hero_id, vitals))
}

pub(super) async fn load_vitals_or_refuse(
    app: &AppState,
    hero_id: u64,
    caster_seat: Option<u64>,
    target_seat: Option<u64>,
    missing_reason: &'static str,
) -> Result<HeroVitals, NarrativeMagicOutcome> {
    match hero_vitals(app, hero_id).await {
        Ok(Some(vitals)) => Ok(vitals),
        Ok(None) => Err(refused_outcome(
            caster_seat,
            target_seat,
            missing_reason,
            format!("Hero {hero_id} has no live vitals."),
        )),
        Err(error) => Err(refused_outcome(
            caster_seat,
            target_seat,
            error.key(),
            format!("Could not read hero vitals: {error}"),
        )),
    }
}

pub(super) async fn resolve_seat_hero(app: &AppState, seat: u64) -> Option<u64> {
    if let Ok(mut open) = app.seats().open().await
        && let Some(hero_id) = open.books().record_at(seat).and_then(|record| record.hero)
    {
        return Some(hero_id);
    }
    let table = store::load(app).await.ok()??;
    table
        .seat(SeatId::new(seat))
        .and_then(|creation| creation.hero.as_ref())
        .map(|hero| hero.hero)
}

pub(super) async fn resolve_hero_seat(app: &AppState, hero_id: u64) -> Option<u64> {
    if let Ok(mut open) = app.seats().open().await
        && let Some(record) = open
            .books()
            .records()
            .iter()
            .find(|record| record.hero == Some(hero_id))
    {
        return Some(record.seat);
    }
    let table = store::load(app).await.ok()??;
    table.public_seats().into_iter().find_map(|public| {
        let creation = table.seat(public.seat)?;
        creation
            .hero
            .as_ref()
            .filter(|hero| hero.hero == hero_id)
            .map(|_| public.seat.get())
    })
}

pub(super) fn refused_outcome(
    caster_seat: Option<u64>,
    target_seat: Option<u64>,
    reason: &str,
    summary: String,
) -> NarrativeMagicOutcome {
    NarrativeMagicOutcome {
        applied: false,
        summary,
        caster_seat,
        target_seat,
        hp_before: None,
        hp_after: None,
        max_hp: None,
        slot_spent: None,
        healed_amount: None,
        roll_total: None,
        refused_reason: Some(reason.to_owned()),
    }
}

pub(super) fn saturating_u16(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn format_opt<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |inner| inner.to_string())
}

pub(super) fn record_outcome_line(app: &AppState, kind: &str, outcome: &NarrativeMagicOutcome) {
    let caster = format_opt(outcome.caster_seat);
    let target = format_opt(outcome.target_seat);
    if outcome.applied {
        let slot = format_opt(outcome.slot_spent);
        let healed = format_opt(outcome.healed_amount);
        let roll = format_opt(outcome.roll_total);
        let hp = match (outcome.hp_before, outcome.hp_after, outcome.max_hp) {
            (Some(before), Some(after), Some(max)) => format!("{before}->{after}/{max}"),
            _ => "-".to_owned(),
        };
        app.record_line(format!(
            "NARRATIVE magic_applied kind={kind} caster_seat={caster} target_seat={target} \
             slot_spent={slot} healed={healed} roll_total={roll} hp={hp}"
        ));
    } else {
        let reason = outcome.refused_reason.as_deref().unwrap_or("refused");
        app.record_line(format!(
            "NARRATIVE magic_refused kind={kind} caster_seat={caster} target_seat={target} \
             reason={reason}"
        ));
    }
}

pub(super) async fn refresh_live_vitals(app: &AppState) {
    if !app.refresh_party_heroes().await {
        app.announce_change();
    }
}
