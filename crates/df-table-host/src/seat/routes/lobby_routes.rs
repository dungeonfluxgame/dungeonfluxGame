//! Lobby lifecycle and start orchestration: hero selection (`choose_hero`), leaving (`leave`),
//! Ready / Unready / Start state machine (`lobby_step`), rules-version compatibility checks,
//! party assembly (`start_party`), and scenario launch/relaunch.

use std::sync::Arc;

use df_playground::look::wire::PackStatus;
use df_playground::seat::wire::{LobbyStep, SeatCard, SeatIntentReply};
use df_table::lobby::LobbyAction;

use super::helpers::{broadcast_lobby_update, check_seat_custody, holds, now_ms, require_host};
use super::saves_routes::ensure_checkpoint_saved_for_continue;
use crate::seat::book::{Book, SeatRecord};
use crate::seat::key::KeyHash;
use crate::seat::live_state::load_checkpoint;
use crate::seat::request::SeatError;
use crate::seat::scenario::{self, HeroLaunch, persona_of};
use crate::seat::table::{self, ActionResult};
use crate::state::AppState;

/// The hero the player plays at their seat, one of their own (`SeatAction::Hero`).
pub(super) async fn choose_hero(
    state: &Arc<AppState>,
    key: &KeyHash,
    hero: u64,
) -> Result<SeatCard, SeatError> {
    let mut open = state.seats().open().await?;
    // The day's Start holds the party it claimed: a seat does not change hero under it. Checked
    // while the seat book is held, and the Start reads its party from the book only after its
    // claim, so either this change is in the party the Start reads or it is refused here.
    if crate::creation::start_claimed(state).await {
        return Err(SeatError::NotApplied);
    }
    // A seat's lobby Ready was for the hero it had: it is taken back first, under the same lock,
    // and a Ready that cannot be taken back keeps the old hero (the phone may ask again).
    let playing = open
        .books()
        .seat_of(key)
        .map(|record| (record.seat, record.hero));
    if let Some((seat, _)) = playing {
        check_seat_custody(state, seat).await?;
    }
    if let (Some((seat, current)), Ok(engine)) = (playing, state.engine())
        && current != Some(hero)
        && !matches!(table::take_ready_back(engine, seat).await, Ok(true))
    {
        return Err(SeatError::NotApplied);
    }
    let card = open.books().choose_hero(key, hero)?;
    open.save(Book::Seats).await?;
    drop(open);
    state.record_line(format!("SEAT hero_chosen seat={} hero={hero}", card.seat));
    // A hero locked in before a pack item existed gets it made as it comes to the table; an
    // item being made or that failed is not asked again here (`look pack` makes it again).
    if let Some(look) = state.look()
        && let Err(error) = look
            .make_pack(state, hero, None, |status| *status == PackStatus::Missing)
            .await
    {
        state.record_line(format!(
            "LOOK failed hero={hero} stage=pack cause={}",
            error.key()
        ));
    }
    Ok(card)
}

fn lobby_action(action: LobbyStep) -> LobbyAction {
    match action {
        LobbyStep::Ready => LobbyAction::Ready,
        LobbyStep::Unready => LobbyAction::Unready,
        LobbyStep::Leave => LobbyAction::Leave,
        LobbyStep::Start => LobbyAction::Start,
    }
}

/// Takes `seat` off the table (when the table has it) and out of the book. A phone's Leave names
/// its key (`holder`), which must still hold the seat once the book is locked (`holds`); the dev
/// route (`None`) takes the seat from whoever holds it.
pub(super) async fn leave(
    state: &AppState,
    holder: Option<&KeyHash>,
    seat: u64,
) -> Result<SeatIntentReply, SeatError> {
    let mut open = state.seats().open().await?;
    if let Some(holder) = holder {
        holds(open.books(), holder, seat)?;
    }
    let engine = state.engine()?;
    let view = table::quiet_view(engine, seat).await?;
    if table::is_seated(&view) {
        match table::act(engine, seat, LobbyAction::Leave).await? {
            ActionResult::Applied => {}
            ActionResult::Declined(reason) => return Ok(SeatIntentReply::Declined { reason }),
            ActionResult::NotApplied => return Err(SeatError::NotApplied),
        }
    }
    open.books().free(seat);
    state.seats().release_host(seat);
    let promoted_host = state.seats().promote_fifo_host(open.books());
    open.save(Book::Seats).await?;
    drop(open);
    state.seats().talk().forget_seat(seat);
    // The seat is out of creation; its hero's finished build is kept for the hero (`creation`).
    crate::creation::release_seat(state, seat).await?;
    state.record_line(format!("SEAT left seat={seat}"));
    if let Some(next_host) = promoted_host {
        state.record_line(format!("SEAT host promoted seat={next_host} source=fifo"));
    }
    // The TV lobby follows the table as it gathers: a seat taken off it goes off the TV now.
    broadcast_lobby_update(state).await;
    Ok(SeatIntentReply::Left)
}

/// A step of the seat in the lobby (`SeatAction::Lobby`): ready, not ready, start the day (the
/// table's scenario runs), leave the table.
pub(super) async fn lobby_step(
    state: &Arc<AppState>,
    holder: &KeyHash,
    seat: u64,
    said: u64,
    action: LobbyStep,
) -> Result<SeatIntentReply, SeatError> {
    if action == LobbyStep::Leave {
        // Once the game has started the seat is not taken off the table: its player has left the
        // game, and the seat stays reserved for them (`presence`).
        if !table::is_gathering(&table::quiet_view(state.engine()?, seat).await?) {
            crate::seat::presence::leave_play(state, seat, now_ms()).await?;
            return Ok(SeatIntentReply::Left);
        }
        return leave(state, Some(holder), seat).await;
    }
    // Start is a host control: refused before anything of the start is claimed or changed, and it
    // waits for live image generation (when required) and the story of the adventure.
    if action == LobbyStep::Start {
        require_host(state, "start", seat)?;
        if state.imagegen_required() && !state.look().is_some_and(|look| look.generates()) {
            state.record_line_and_echo(format!(
                "SEAT start refused reason=imagegen_unavailable seat={seat}"
            ));
            return Ok(SeatIntentReply::Declined {
                reason: crate::imagegen::IMAGEGEN_UNAVAILABLE_MESSAGE.to_owned(),
            });
        }
        crate::seat::adventure::require_opening_ready(state, seat)?;
        crate::seat::adventure::require_story(state, seat).await?;
    }
    // A seat gone away leaves the lobby first: it neither blocks the start nor joins the day.
    if action == LobbyStep::Start {
        crate::seat::presence::sweep(state, now_ms()).await?;
        // A Start the lobby committed whose scenario never launched is launched again, not
        // started a second time.
        if crate::creation::start_committed(state).await {
            // The intent to commit is recorded before the lobby commits. A lobby that still
            // gathers never committed (the host stopped in between): the stale intent is released
            // and this Start goes on as a new one. A lobby that moved on is launched again.
            if table::is_gathering(&table::quiet_view(state.engine()?, seat).await?) {
                // A live intent belongs to the Start that wrote it: only an intent past its lease
                // (a host that stopped) is released.
                if !crate::creation::start_intent_stale(state).await {
                    return Ok(SeatIntentReply::Declined {
                        reason: "A Start is already under way. Wait a moment.".to_owned(),
                    });
                }
                crate::creation::release_start(state).await?;
            } else {
                return relaunch(state, seat).await;
            }
        } else if !table::is_gathering(&table::quiet_view(state.engine()?, seat).await?)
            && let Some(checkpoint) = load_checkpoint(state)
            && checkpoint.in_play
        {
            // Host reconnected and pressed Play while the table is already in play: close any
            // lingering lobby overlay, ensure the live session is resumed, and broadcast the
            // change so all connected ready guest seats transition cleanly into the active view.
            crate::seat::room::close_lobby(state).await;
            let _ =
                crate::seat::live_state::restore_and_resume_live_session(state, &checkpoint).await;
            state.announce_change();
            return Ok(SeatIntentReply::Applied);
        }
    }
    // A seat building a hero is ready when its build is submitted (`creation`).
    // If a saved hero fails current rules-version compatibility (`A03`), return a clear,
    // actionable decline explaining the older rules version and how to refresh or re-seat.
    if action == LobbyStep::Ready {
        match crate::creation::ready_waits(state, seat).await {
            Ok(None) => {}
            Ok(Some(reason)) => {
                if let Some(incompatible_reason) =
                    rules_version_incompatibility_message(state, seat, Some(&reason)).await
                {
                    return Ok(decline_rules_version_incompatible(
                        state,
                        seat,
                        incompatible_reason,
                    ));
                }
                return Ok(SeatIntentReply::Declined { reason });
            }
            Err(SeatError::NotApplied) => {
                let incompatible_reason = rules_version_incompatibility_message(state, seat, None)
                    .await
                    .unwrap_or_else(|| {
                        "This saved hero was created under an older rules version and cannot be readied as-is. Open Characters to refresh your hero build, or choose a fresh hero to re-seat.".to_owned()
                    });
                return Ok(decline_rules_version_incompatible(
                    state,
                    seat,
                    incompatible_reason,
                ));
            }
            Err(error) => return Err(error),
        }
    }
    // The day does not start while a build is unfinished. Creation is claimed first, readiness
    // checked and the table marked started in one locked step, so no phone can reopen a draft
    // between the check and the lobby's commit; a lobby that then declines releases the claim.
    let mut claimed = None;
    let mut party = Vec::new();
    if action == LobbyStep::Start {
        match crate::creation::claim_start(state, seat).await? {
            crate::creation::StartClaim::Waits(reason) => {
                return Ok(SeatIntentReply::Declined { reason });
            }
            crate::creation::StartClaim::Claimed(started) => claimed = Some(started),
            crate::creation::StartClaim::NoTable => {}
        }
        // One sequence: claim, then read the party (the Hero action is refused while claimed, and
        // is in this read when it came first), then commit. A party whose heroes are not the ones
        // creation claimed is not launched.
        let read = async {
            let party = start_party(state, now_ms()).await?;
            check_scenario(state, seat, &party).await?;
            Ok::<_, SeatError>(party)
        }
        .await;
        match read {
            Ok(read) => party = read,
            Err(error) => {
                release_claim(state, claimed.is_some()).await;
                return Err(error);
            }
        }
        if claimed.is_some() && !crate::creation::party_matches(state, &party).await {
            release_claim(state, true).await;
            return Ok(SeatIntentReply::Declined {
                reason: "A hero changed while the day was starting. Try Start again.".to_owned(),
            });
        }
    }
    // The commit is recorded durably BEFORE the lobby commits (an intent), so a stop between the
    // two is recoverable either way (see above): a write that fails stops the Start here.
    if claimed.is_some()
        && let Err(error) = crate::creation::mark_committed(
            state,
            party
                .iter()
                .filter_map(|record| record.hero.map(|hero| (record.seat, hero)))
                .collect(),
        )
        .await
    {
        release_claim(state, true).await;
        return Err(error);
    }
    // The seat is still the holder's when the table is asked: the book is held across the
    // submission, as every handoff of a seat holds it, so no other phone takes the seat between
    // this look and the action.
    let acted = async {
        let mut open = state.seats().open().await?;
        holds(open.books(), holder, seat)?;
        table::act_as(state.engine()?, holder, seat, lobby_action(action), said).await
    }
    .await;
    let reply = match acted {
        Ok(ActionResult::Applied) => SeatIntentReply::Applied,
        Ok(ActionResult::Declined(reason)) => SeatIntentReply::Declined { reason },
        Ok(ActionResult::NotApplied) => {
            release_claim(state, claimed.is_some()).await;
            return Err(SeatError::NotApplied);
        }
        Err(error) => {
            release_claim(state, claimed.is_some()).await;
            return Err(error);
        }
    };
    if reply != SeatIntentReply::Applied {
        release_claim(state, claimed.is_some()).await;
    }
    // A Ready the lobby took is for the hero the seat is bound to: else it is taken back.
    if action == LobbyStep::Ready && reply == SeatIntentReply::Applied {
        if !crate::creation::ready_bound(state, seat).await {
            let _ = table::take_ready_back(state.engine()?, seat).await;
            return Ok(SeatIntentReply::Declined {
                reason: "Your hero changed: choose I'm ready again.".to_owned(),
            });
        }
        // Reflect the player's Ready state on the TV lobby immediately; the host then taps
        // Start the game explicitly (even on a solo table).
        broadcast_lobby_update(state).await;
    }
    if action == LobbyStep::Unready && reply == SeatIntentReply::Applied {
        crate::creation::reopen_after_unready(state, seat).await?;
        broadcast_lobby_update(state).await;
    }
    if action == LobbyStep::Start && reply == SeatIntentReply::Applied {
        let scenario = start_scenario(state, seat, party).await;
        crate::seat::room::close_lobby(state).await;
        if scenario.is_ok()
            && let Some(started) = claimed
        {
            crate::creation::start_play(state, started).await;
        }
        state.announce_change();
        scenario?;
    }
    Ok(reply)
}

/// Records a rules-version-incompatibility refusal for `seat`, posts the actionable guidance note
/// to the seat's phone, and returns the matching `SeatIntentReply::Declined` response (`A03`).
fn decline_rules_version_incompatible(
    state: &AppState,
    seat: u64,
    reason: String,
) -> SeatIntentReply {
    state.record_line(format!(
        "SEAT ready_refused reason=rules_version_incompatible seat={seat}"
    ));
    state.seats().talk().note(seat, &reason);
    SeatIntentReply::Declined { reason }
}

/// Checks whether `seat`'s currently selected saved hero failed rules-version compatibility
/// (`A03`): true when the hero already has saved `base_picks` that no longer derive under the
/// current rules or was demoted back to draft (`"Finish your hero first"`). Returns a clear,
/// actionable message offering a direct path to refresh in Characters or re-seat.
async fn rules_version_incompatibility_message(
    state: &AppState,
    seat: u64,
    waits_reason: Option<&str>,
) -> Option<String> {
    let mut open = state.seats().open().await.ok()?;
    let books = open.books();
    let hero_id = books.record_at(seat)?.hero?;
    let hero = books.hero(hero_id)?;
    let has_saved_picks = !hero.base_picks.is_empty();
    let picks_incompatible = has_saved_picks
        && df_rules::hero::derive_hero(&format!("hero-{}", hero.id), &hero.name, &hero.base_picks)
            .is_err();
    let demoted_saved_hero = has_saved_picks
        && waits_reason.is_some_and(|reason| reason.contains("Finish your hero first"));
    if !picks_incompatible && !demoted_saved_hero && waits_reason.is_some() {
        return None;
    }
    let hero_name = if hero.name.trim().is_empty() {
        "This saved hero"
    } else {
        hero.name.trim()
    };
    Some(format!(
        "{hero_name} was created under an older rules version and needs a quick refresh before readying. Open Characters to review and re-confirm your hero, or pick a fresh hero to re-seat."
    ))
}

/// Launches again the scenario of a Start the lobby committed and creation still holds (the host
/// stopped between the commit and the launch, or the launch failed): the party is the seats the
/// lobby seated that are here, and the claim ends only when the launch succeeds.
async fn relaunch(state: &Arc<AppState>, seat: u64) -> Result<SeatIntentReply, SeatError> {
    // Exactly the party the intent recorded, not whoever the seat book shows now.
    let recorded = crate::creation::intent_party(state).await;
    let party: Vec<SeatRecord> = party_of(state, now_ms(), false)
        .await?
        .into_iter()
        .filter(|record| {
            record
                .hero
                .is_some_and(|hero| recorded.contains(&(record.seat, hero)))
        })
        .collect();
    if party.len() != recorded.len() {
        state.record_line(format!(
            "SEAT start_relaunch_refused seat={seat} recorded={} here={}",
            recorded.len(),
            party.len()
        ));
        return Ok(SeatIntentReply::Declined {
            reason: "The party that was starting is not all here. Wait for them.".to_owned(),
        });
    }
    state.record_line(format!(
        "SEAT start_relaunch seat={seat} party={}",
        party.len()
    ));
    start_scenario(state, seat, party).await?;
    crate::seat::room::close_lobby(state).await;
    crate::creation::end_launch(state).await;
    state.announce_change();
    Ok(SeatIntentReply::Applied)
}

/// Gives back creation's claim on the day's start when the lobby did not start the day.
async fn release_claim(state: &AppState, claimed: bool) {
    if claimed && let Err(error) = crate::creation::release_start(state).await {
        state.record_line(format!("CREATION release_failed error={}", error.key()));
    }
}

/// The party a Start begins the day for, read while the lobby gathers: the book's records of every
/// seat the lobby has seated and that is not away at `now_ms` (`presence`), in seat order. A seat
/// away never joins, whatever character it is bound to.
pub(crate) async fn start_party(
    state: &AppState,
    now_ms: u64,
) -> Result<Vec<SeatRecord>, SeatError> {
    party_of(state, now_ms, true).await
}

/// The seats that are here and seated, in seat order; those of a lobby that still gathers when
/// `gathering`, else of one that has committed.
async fn party_of(
    state: &AppState,
    now_ms: u64,
    gathering: bool,
) -> Result<Vec<SeatRecord>, SeatError> {
    let mut records = state.seats().open().await?.books().records().to_vec();
    records.sort_by_key(|record| record.seat);
    let engine = state.engine()?;
    let mut party = Vec::with_capacity(records.len());
    for record in records {
        // A held seat is still at the table: the party is the table's, whoever is held.
        let view = table::authoritative(engine, record.seat).await?;
        let here = !crate::seat::presence::is_away(record.last_seen_ms, now_ms);
        if table::is_gathering(&view) == gathering && table::is_seated(&view) && here {
            party.push(record);
        }
    }
    Ok(party)
}

/// That the table's scenario, when it has one, can start the day for the whole party: every seat
/// at the table has its hero in the library with its look locked in (`no_hero_to_play` for the
/// seat starting, `party_not_ready` naming another). Checked before the lobby starts (which waits
/// for every seat to be ready), so the table never plays with nothing running.
async fn check_scenario(
    state: &AppState,
    seat: u64,
    party: &[SeatRecord],
) -> Result<(), SeatError> {
    if state.seats().scenario().is_none() {
        return Ok(());
    }
    if !party.iter().any(|record| record.seat == seat) {
        return Err(SeatError::UnknownSeat { seat });
    }
    let mut open = state.seats().open().await?;
    let books = open.books();
    match party
        .iter()
        .find(|record| !books.card_of(record).hero_locked)
    {
        None => Ok(()),
        Some(record) if record.seat == seat => Err(SeatError::NoHeroToPlay),
        Some(record) => Err(SeatError::PartyNotReady { seat: record.seat }),
    }
}

/// The game started from a phone: the table's scenario, when it has one, starts one day for the
/// whole party (every seat at the table, in seat order), and each seat now plays its hero's
/// persona.
async fn start_scenario(
    state: &Arc<AppState>,
    seat: u64,
    party: Vec<SeatRecord>,
) -> Result<(), SeatError> {
    let story_adventure = crate::seat::adventure::is_story(state);
    let Some(scenario) = state.seats().scenario() else {
        let mode = crate::seat::adventure::mode(state);
        if let crate::seat::adventure::AdventureMode::Resume(save_id) = &mode {
            let dir = crate::seat::saves::saves_directory(state);
            let lookup = save_id.clone();
            let save = crate::blocking::run_blocking(
                move || crate::seat::saves::read_save(&dir, &lookup),
                SeatError::Storage {
                    cause: crate::io_cause::IoCause::Other,
                },
            )
            .await?;
            let seats: Vec<u64> = party.iter().map(|record| record.seat).collect();
            crate::seat::saves::restore_live(state, &save, &seats).await?;
            state.seats().set_active_save_id(Some(save.id.clone()));
            state.seats().set_runner_state(Some(save.runner.clone()));
            if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(state)
                && crate::seat::live_state::restore_and_resume_live_session(state, &checkpoint)
                    .await
            {
                return Ok(());
            }
        } else {
            let seats: Vec<u64> = party.iter().map(|record| record.seat).collect();
            let forgotten = state.seats().talk().start_story_clean(&seats);
            if forgotten > 0 {
                state.record_line(format!(
                    "SEAT story_log_cleared seats={} lines={forgotten}",
                    scenario::seats_text(seats.iter().copied())
                ));
            }
        }
        let mode_key = mode.key().to_owned();
        state.narrative().open_opening_scene(state, mode).await;
        let checkpoint = crate::seat::live_state::snapshot_from_state(state, &mode_key);
        crate::seat::live_state::save_checkpoint(state, &checkpoint);
        let _ = ensure_checkpoint_saved_for_continue(state).await;
        return Ok(());
    };
    let launches = {
        let mut open = state.seats().open().await?;
        let books = open.books();
        let mut launches = Vec::with_capacity(party.len());
        for record in &party {
            let hero = record.hero.and_then(|hero| books.hero(hero));
            let Some(launch) = HeroLaunch::of(record, hero) else {
                let unbound: Vec<(u64, Option<String>)> =
                    party.iter().map(|record| (record.seat, None)).collect();
                drop(open);
                scenario::not_started(state, &unbound, "no_hero").await;
                return Err(SeatError::NotApplied);
            };
            launches.push(launch);
        }
        for launch in &launches {
            books.bind_persona(launch.seat, Some(&persona_of(launch.hero.id)))?;
        }
        open.save(Book::Seats).await?;
        launches
    };
    if launches.is_empty() {
        scenario::not_started(state, &[(seat, None)], "no_party").await;
        return Err(SeatError::NotApplied);
    }
    // A Start is a new adventure: the party's Story pages start clean before the opening is
    // heard (live run 4b: the last story's closing word stood on the phone into the next one).
    let resuming = crate::seat::adventure::is_resume(state);
    if !resuming {
        // TODO(DEV-12): a Start test that the seat's view has no line or notice of the day before.
        let seats: Vec<u64> = launches.iter().map(|launch| launch.seat).collect();
        let forgotten = state.seats().talk().start_story_clean(&seats);
        state.record_line(format!(
            "SEAT story_log_cleared seats={} lines={forgotten}",
            scenario::seats_text(seats.iter().copied())
        ));
        // Play the opening stinger + DM intro (with TV-only ElevenLabs TTS) of the
        // story written in the lobby FIRST, then programmatically launch the opening scene runner.
        state
            .narrative()
            .kickoff_story_and_intro(state, story_adventure)
            .await;
    }
    // A day that did not start is not an answered Start: the claim stays, to be launched again.
    let adventure = crate::seat::adventure::mode(state);
    if scenario::launch(state, scenario, launches, adventure).await {
        Ok(())
    } else {
        Err(SeatError::NotApplied)
    }
}
