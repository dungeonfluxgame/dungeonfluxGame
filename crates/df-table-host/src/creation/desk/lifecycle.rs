//! Lobby submission, readiness checks, start claims, launch hand-off, and seat release for the
//! creation desk.

use std::sync::Arc;

use df_playground::pages::creation::{BuildState, CreationView};
use df_table::creation::{CreationOutcome, SeatCreationState};
use df_table::identity::SeatId;
use df_table::lobby::LobbyAction;

use crate::creation::request::{CreationRouteError, StartView, StartedHero};
use crate::creation::rules::HeroRules;
use crate::creation::store;
use crate::creation::vitals;
use crate::seat::key::KeyHash;
use crate::seat::request::SeatError;
use crate::seat::table::{self, ActionResult};
use crate::state::AppState;

use super::steps::{
    CLAIM_LEASE_MS, clock_ms, hero_of, lobby_gathers, recover_claim, seat_error, seat_hero, step,
    step_for, transition_line,
};

/// The lobby's answer to `action` for `seat`: applied, or why not.
async fn lobby(app: &AppState, seat: u64, action: LobbyAction) -> Result<(), CreationRouteError> {
    match table::act(app.engine().map_err(SeatError::from)?, seat, action).await? {
        ActionResult::Applied => Ok(()),
        ActionResult::Declined(reason) => Err(CreationRouteError::LobbyDeclined { reason }),
        ActionResult::NotApplied => Err(SeatError::NotApplied.into()),
    }
}

/// The reviewed build becomes the hero and the seat is ready in the lobby. A lobby that does not
/// take the ready leaves the build reviewing.
pub(crate) async fn submit(
    app: &Arc<AppState>,
    seat: u64,
    holder: &KeyHash,
) -> Result<CreationView, CreationRouteError> {
    let hero = hero_of(app, seat).await?;
    // The hero's vitals start whole and its starting equipment goes into its inventory before the
    // build is Ready anywhere: Ready is derived from the delivered kit, so neither the creation
    // record nor the lobby can show a seat ready that was not given what it plays with. Waiting
    // is not success.
    vitals::submitted(app, hero.hero).await?;
    match vitals::give_kit(app, hero.hero).await? {
        vitals::KitOutcome::Given | vitals::KitOutcome::AlreadyGiven => {}
        vitals::KitOutcome::Waits(reason) => {
            return Err(CreationRouteError::KitNotGiven { reason });
        }
    }
    let submitted = step_for(app, seat, Some(hero.hero), |table, seat, lines| {
        lines.push(transition_line(&table.submit(seat)?, None));
        // The Ready this submit writes is for the build as this catalog derives it: a catalog
        // migration's reconciliation no longer takes the seat's Ready back.
        table.settle_lobby(seat);
        Ok(())
    })
    .await?;
    // The draft may have changed while the kit was handed out: Ready stands only for the build
    // whose kit was delivered, read again from the saved records.
    if !vitals::kit_matches(app, hero.hero).await? {
        step_for(app, seat, Some(hero.hero), |table, seat, lines| {
            lines.push(transition_line(&table.reopen(seat)?, None));
            Ok(())
        })
        .await?;
        return Err(CreationRouteError::KitNotGiven {
            reason: "build_changed".to_owned(),
        });
    }
    // Snapshot the saved base character (picks + backstory + revision) and queue any missing
    // profile photos or 3-view character reference sheet for the UI.
    {
        match app.seats().open().await {
            Ok(mut open) => match open
                .books()
                .snapshot_base(hero.hero, submitted.picks.clone())
            {
                Ok(()) => {
                    if let Err(error) = open.save(crate::seat::book::Book::Heroes).await {
                        app.record_line(format!(
                            "CREATION snapshot_base_save_failed hero={} error={}",
                            hero.hero,
                            error.key()
                        ));
                    }
                }
                Err(error) => {
                    app.record_line(format!(
                        "CREATION snapshot_base_failed hero={} error={}",
                        hero.hero,
                        error.key()
                    ));
                }
            },
            Err(error) => {
                app.record_line(format!(
                    "CREATION snapshot_base_open_failed hero={} error={}",
                    hero.hero,
                    error.key()
                ));
            }
        }
    }
    if let Some(look) = app.look() {
        let _ = look
            .make_pack(app, hero.hero, None, |status| {
                matches!(
                    status,
                    df_playground::look::wire::PackStatus::Missing
                        | df_playground::look::wire::PackStatus::Failed { .. }
                )
            })
            .await;
    }
    // One authority: the binding is checked and the lobby's Ready written while the seat book is
    // held, and the Hero action and the look start change the binding only under that same lock
    // (and take the lobby's Ready back there). So no poll or Start can see Ready for a hero the
    // seat is not bound to.
    // The build is read again under the same lock: a Reopen since the submit takes its lobby
    // Ready back under this lock too (`reopen`), so the lobby's Ready is written only for a build
    // that is Ready now, with its kit delivered.
    let ready = {
        let mut open = app.seats().open().await.map_err(CreationRouteError::from)?;
        // The key that asked still holds the seat: a Submit let in before the seat changed hands
        // never makes its next holder ready.
        crate::seat::routes::holds(open.books(), holder, seat)?;
        let bound = open.books().record_at(seat).and_then(|record| record.hero);
        let result = if bound != Some(hero.hero) {
            Err(CreationRouteError::KitNotGiven {
                reason: "hero_changed".to_owned(),
            })
        } else if !build_ready(app, seat, hero.hero).await? {
            Err(CreationRouteError::KitNotGiven {
                reason: "build_changed".to_owned(),
            })
        } else {
            lobby(app, seat, LobbyAction::Ready).await
        };
        drop(open);
        result
    };
    if let Err(error) = ready {
        step_for(app, seat, Some(hero.hero), |table, seat, lines| {
            if table
                .seat(seat)
                .is_some_and(|creation| creation.state == SeatCreationState::Ready)
            {
                lines.push(transition_line(&table.reopen(seat)?, None));
            }
            Ok(())
        })
        .await?;
        return Err(error);
    }
    // Reflect Ready immediately on the TV lobby; the host taps Start the game explicitly.
    crate::seat::lobby::show(app).await;
    Ok(submitted)
}

/// Whether the seat's build is the hero `hero`'s, Ready, with that build's kit delivered: read from
/// the saved records.
async fn build_ready(app: &AppState, seat: u64, hero: u64) -> Result<bool, CreationRouteError> {
    let ready = store::load(app).await?.is_some_and(|table| {
        table.seat(SeatId::new(seat)).is_some_and(|creation| {
            creation.state == SeatCreationState::Ready
                && creation
                    .hero
                    .as_ref()
                    .is_some_and(|known| known.hero == hero)
        })
    });
    Ok(ready && vitals::kit_matches(app, hero).await?)
}

/// A ready seat goes back to reviewing, and is not ready in the lobby. The lobby's Ready is taken
/// back under the seat book's lock, where Submit writes it: a Submit that read the build Ready
/// before this reopen wrote its Ready first, and this takes it back.
pub(crate) async fn reopen(app: &AppState, seat: u64) -> Result<CreationView, CreationRouteError> {
    let reopened = step(app, seat, |table, seat, lines| {
        lines.push(transition_line(&table.reopen(seat)?, None));
        Ok(())
    })
    .await?;
    let open = app.seats().open().await.map_err(CreationRouteError::from)?;
    let unready = lobby(app, seat, LobbyAction::Unready).await;
    drop(open);
    unready?;
    Ok(reopened)
}

/// Why the lobby's Ready waits for `seat`'s build: its sentence while the seat builds a hero whose
/// build is not submitted; none for a seat that builds no hero in creation (a hero bound to a
/// character, a look not locked in). The seat takes up its current hero's build first, so a
/// changed hero is never ready on the old hero's build.
pub(crate) async fn ready_waits(app: &AppState, seat: u64) -> Result<Option<String>, SeatError> {
    let builds = match seat_hero(app, seat).await {
        Ok((_, builds)) => builds,
        Err(CreationRouteError::NoHero { .. }) => {
            let plays = app
                .seats()
                .open()
                .await?
                .books()
                .record_at(seat)
                .is_some_and(|record| record.persona.is_some());
            if plays {
                return Ok(None);
            }
            return Ok(Some(
                "Choose or make a hero first before saying you're ready.".to_owned(),
            ));
        }
        Err(error) => return Err(seat_error(error)),
    };
    if !builds {
        return Ok(None);
    }
    let view = step(app, seat, |_, _, _| Ok(()))
        .await
        .map_err(seat_error)?;
    if view.state != BuildState::Ready {
        return Ok(Some(
            "Finish your hero first: choose I'm ready on your hero's build.".to_owned(),
        ));
    }
    // A Ready build whose equipment was not delivered is not ready for the lobby either.
    let delivered = match seat_hero(app, seat).await {
        Ok((hero, _)) => vitals::kit_matches(app, hero.hero)
            .await
            .map_err(seat_error)?,
        Err(error) => return Err(seat_error(error)),
    };
    Ok((!delivered)
        .then(|| "Your starting equipment is not ready yet: choose I'm ready again.".to_owned()))
}

/// What claiming creation for the day's start came to.
pub(crate) enum StartClaim {
    /// Nothing is building: no record, so the lobby decides alone.
    NoTable,
    /// A build is not ready or no longer derives in full: why, in a sentence for the lobby.
    Waits(String),
    /// Creation checked every build and marked the table started, in one step under the record's
    /// lock: no phone can reopen a draft after it. The heroes are handed on after the lobby moves.
    Claimed(StartView),
}

/// Claims creation for the day's start before the lobby commits: readiness is checked and the
/// table marked started in one locked step. The caller releases the claim (`release_start`) when
/// the lobby then declines.
pub(crate) async fn claim_start(app: &AppState, seat: u64) -> Result<StartClaim, SeatError> {
    let gathering = lobby_gathers(app, seat).await.map_err(seat_error)?;
    claim_start_with(app, gathering).await
}

/// `claim_start` for a lobby reading `gathering` already taken.
pub(in crate::creation) async fn claim_start_with(
    app: &AppState,
    gathering: bool,
) -> Result<StartClaim, SeatError> {
    match start_with(app, Some(gathering)).await {
        Ok(started) => Ok(StartClaim::Claimed(started)),
        Err(CreationRouteError::NotOpen) => Ok(StartClaim::NoTable),
        Err(
            error @ (CreationRouteError::SeatsNotReady { .. }
            | CreationRouteError::BuildIncomplete { .. }
            | CreationRouteError::NoSeats
            | CreationRouteError::Started),
        ) => Ok(StartClaim::Waits(format!(
            "A hero is not finished: every build must be ready before the day starts ({error})."
        ))),
        // The table's saved heroes cannot be used: said to the lobby, not collapsed.
        Err(error @ CreationRouteError::CatalogChanged { .. }) => Ok(StartClaim::Waits(format!(
            "{error}. Ask the host to open a fresh table."
        ))),
        Err(error) => Err(seat_error(error)),
    }
}

/// Whether every hero the party's seats are bound to is the hero creation claimed for that seat:
/// a hero changed between the claim and the party's read is not launched.
pub(crate) async fn party_matches(app: &AppState, party: &[crate::seat::book::SeatRecord]) -> bool {
    let Ok(Some(table)) = store::load(app).await else {
        return false;
    };
    party.iter().all(|record| {
        record.hero.is_none_or(|hero| {
            table
                .seat(SeatId::new(record.seat))
                .and_then(|creation| creation.hero.as_ref())
                .is_some_and(|claimed| claimed.hero == hero)
        })
    })
}

/// The lobby committed the Start: the claim now waits for the scenario's launch, durably.
pub(crate) async fn mark_committed(
    app: &AppState,
    party: Vec<(u64, u64)>,
) -> Result<(), SeatError> {
    let now_ms = clock_ms();
    store::change(app, move |table| {
        let mut table = table.ok_or(CreationRouteError::NotOpen)?;
        table.set_committed(party, now_ms);
        Ok((table, ()))
    })
    .await
    .map_err(seat_error)
}

/// Whether the recorded commit intent is past its lease: no Start is still in flight for it.
pub(crate) async fn start_intent_stale(app: &AppState) -> bool {
    let now_ms = clock_ms();
    store::load(app)
        .await
        .ok()
        .flatten()
        .is_some_and(|table| table.claim_expired(now_ms, CLAIM_LEASE_MS))
}

/// The party the recorded commit intent launches, as (seat, hero) pairs.
pub(crate) async fn intent_party(app: &AppState) -> Vec<(u64, u64)> {
    store::load(app)
        .await
        .ok()
        .flatten()
        .map(|table| table.intent_party().to_vec())
        .unwrap_or_default()
}

/// Whether the seat's lobby Ready is for the hero the seat is bound to now, and for a build that
/// is Ready: the binding is read under the seat book and compared with the hero creation holds
/// for the seat, whose build must still be Ready when the seat builds it (a Reopen since the
/// lobby's check is not ready). A record that cannot be read is not ready. The lobby's own Ready
/// route calls it after the lobby took the Ready, and takes it back when it is false.
pub(crate) async fn ready_bound(app: &AppState, seat: u64) -> bool {
    let Ok(mut open) = app.seats().open().await else {
        return false;
    };
    let books = open.books();
    let record = books.record_at(seat).cloned();
    let bound = record.as_ref().and_then(|record| record.hero);
    let builds = record.as_ref().is_some_and(|record| {
        record.persona.is_none()
            && bound
                .and_then(|hero| books.hero(hero))
                .is_some_and(|hero| hero.locked)
    });
    let Ok(table) = store::load(app).await else {
        return false;
    };
    let built = table.as_ref().and_then(|table| {
        table
            .seat(SeatId::new(seat))
            .and_then(|creation| Some((creation.hero.as_ref()?.hero, creation.state)))
    });
    drop(open);
    // A seat creation holds no hero for has nothing to compare: its Ready is its own. Otherwise
    // the seat must be bound to the very hero creation built, and a build it makes be Ready.
    match built {
        None => true,
        Some((hero, state)) => {
            Some(hero) == bound && (!builds || state == SeatCreationState::Ready)
        }
    }
}

/// Whether the lobby committed a Start whose scenario never launched (a host that stopped, or a
/// launch that failed): the next Start launches it again.
pub(crate) async fn start_committed(app: &AppState) -> bool {
    store::load(app)
        .await
        .ok()
        .flatten()
        .is_some_and(|table| table.is_committed())
}

/// Whether the lobby's Start holds creation now (claimed, not yet committed or released).
pub(crate) async fn start_claimed(app: &AppState) -> bool {
    store::load(app)
        .await
        .ok()
        .flatten()
        .is_some_and(|table| table.is_claimed())
}

/// The lobby declined a start creation had claimed: the table is open for builds again.
pub(crate) async fn release_start(app: &AppState) -> Result<(), SeatError> {
    store::change(app, |table| {
        let mut table = table.ok_or(CreationRouteError::NotOpen)?;
        table.cancel_start();
        Ok((table, ()))
    })
    .await
    .map_err(seat_error)?;
    app.record_line("CREATION start_released".to_owned());
    Ok(())
}

/// The seat said it is not ready in the lobby: its current hero's build reopens, when it was
/// submitted.
pub(crate) async fn reopen_after_unready(app: &AppState, seat: u64) -> Result<(), SeatError> {
    let builds = match seat_hero(app, seat).await {
        Ok((_, builds)) => builds,
        Err(CreationRouteError::NoHero { .. }) => false,
        Err(error) => return Err(seat_error(error)),
    };
    if !builds {
        return Ok(());
    }
    step(app, seat, |table, seat, lines| {
        if table
            .seat(seat)
            .is_some_and(|creation| creation.state == SeatCreationState::Ready)
        {
            lines.push(transition_line(&table.reopen(seat)?, None));
        }
        Ok(())
    })
    .await
    .map(|_| ())
    .map_err(seat_error)
}

/// The seat left the table: it is out of creation, and its hero's finished build is kept for the
/// hero.
pub(crate) async fn release_seat(app: &AppState, seat: u64) -> Result<(), SeatError> {
    let line = store::change(app, move |table| {
        let Some(mut table) = table else {
            return Err(CreationRouteError::NotOpen);
        };
        let left = table.leave(SeatId::new(seat));
        Ok((table, transition_line(&left, None)))
    })
    .await;
    match line {
        Ok(line) => {
            app.record_line(line);
            Ok(())
        }
        Err(CreationRouteError::NotOpen) => Ok(()),
        Err(error) => Err(seat_error(error)),
    }
}

/// The lobby started the game: creation hands every hero on, one sheet each.
pub(crate) async fn start(app: &AppState) -> Result<StartView, CreationRouteError> {
    start_with(app, None).await
}

/// `start`, marking the table as claimed by the lobby's Start when `claim` names whether the lobby
/// still gathers (see `CreationTable::set_claimed`): a gathering lobby then never reopens it until
/// the claim ends, and a stale claim left by an interrupted Start is recovered first.
async fn start_with(app: &AppState, claim: Option<bool>) -> Result<StartView, CreationRouteError> {
    let now_ms = clock_ms();
    let outcome = store::change(app, move |table| {
        let mut table = table.ok_or(CreationRouteError::NotOpen)?;
        if let Some(gathering) = claim {
            recover_claim(&mut table, (gathering, now_ms), &mut Vec::new());
        }
        if claim.is_some() && table.reopen_for_next() {
            // The last day's table, not yet reopened by a phone: it begins anew first.
            table.revalidate(&HeroRules);
        }
        let outcome = table.start()?;
        if claim.is_some() {
            table.set_claimed(now_ms);
        }
        Ok((table, outcome))
    })
    .await?;
    let CreationOutcome { hand_off, heroes } = outcome;
    let ids: Vec<String> = heroes
        .iter()
        .map(|output| output.hero.hero.to_string())
        .collect();
    let next = hand_off
        .machine_target()
        .map_or("none", |id| id.as_str())
        .to_owned();
    app.record_line(format!(
        "CREATION started seats={} heroes={} next={next}",
        heroes.len(),
        ids.join(",")
    ));
    Ok(StartView {
        next_machine: next,
        heroes: heroes
            .into_iter()
            .map(|output| StartedHero {
                seat: output.seat.get(),
                hero: output.hero,
                sheet: output.sheet.as_value().clone(),
                marks: output.marks,
            })
            .collect(),
    })
}

/// The lobby started the game: the heroes creation claimed (`claim_start`) are given their
/// starting equipment, a hero whose inventory was not made at its submit included.
pub(crate) async fn start_play(app: &Arc<AppState>, started: StartView) {
    end_launch(app).await;
    give_kits(app, started).await;
}

/// The scenario launched: the claim ends, so a lobby that gathers again after play reopens it.
pub(crate) async fn end_launch(app: &AppState) {
    // The lobby committed: the claim ends, so a lobby that gathers again after play reopens it.
    if let Err(error) = store::change(app, |table| {
        let mut table = table.ok_or(CreationRouteError::NotOpen)?;
        table.end_claim();
        Ok((table, ()))
    })
    .await
    {
        app.record_line(format!("CREATION release_failed error={}", error.key()));
    }
}

/// Each claimed hero is given its starting equipment; a kit that waits or fails is written to the
/// log (the day's own hand-out, `seat::scenario::kit_for_day`, fails the day on it).
async fn give_kits(app: &Arc<AppState>, started: StartView) {
    for hero in started.heroes {
        match vitals::give_kit(app, hero.hero.hero).await {
            Ok(vitals::KitOutcome::Given | vitals::KitOutcome::AlreadyGiven) => {}
            Ok(vitals::KitOutcome::Waits(reason)) => app.record_line(format!(
                "CREATION refused route=start_play error=kit_waits reason={reason}"
            )),
            Err(error) => app.record_line(format!(
                "CREATION refused route=start_play error={}",
                error.key()
            )),
        }
    }
}
