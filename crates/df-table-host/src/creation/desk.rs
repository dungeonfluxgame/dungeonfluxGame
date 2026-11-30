//! The host's creation machine: the `CreationTable` kept in its saved record (`store`), each seat's
//! hero read from the hero library the look studio fills, the lobby's Ready tied to the build, and
//! one `CREATION` line per step through the host's event log.
//!
//! It owns the steps between the routes and the record; the machine owns every rule of the
//! states and the rules port every number. A step reads the books first (an await), then changes
//! the record on the blocking pool. A build belongs to its hero: a seat always reads and changes
//! the build of the hero it plays now, a new hero's build begins from its look-studio species and
//! class as a quick hero (every slot random unless chosen), a finished build is kept by its hero
//! when the seat leaves or changes hero, and creation opens again for the next start once the
//! lobby gathers after play. Lines carry seats, hero ids, states, slots and counts, never a name.

use df_playground::pages::creation::{BuildChoose, BuildState, CreationView};
use df_playground::pages::wire::HeroSheetView;
use df_rules::local_journey::SpeciesSize;
use df_table::creation::{
    CreationError, CreationOutcome, CreationTable, CreationTransition, Derivation, HeroStart,
    SeatCreationState,
};
use df_table::identity::SeatId;
use df_table::lobby::LobbyAction;
use df_table::machine::{CarryItem, Entry};

use super::request::{CreationRouteError, PublicSeatView, StartView, StartedHero, TableView};
use super::rules::HeroRules;
use super::store;
use super::view::{creation_view, sheet_view, with_vitals};
use super::vitals;
use crate::adapters::{EntropySource, SystemEntropy};
use crate::seat::key::KeyHash;
use crate::seat::request::SeatError;
use crate::seat::table::{self, ActionResult};
use crate::state::AppState;
use std::sync::Arc;

/// One `CREATION transition` line.
pub(crate) fn transition_line(transition: &CreationTransition, slot: Option<&str>) -> String {
    let state = |state: Option<SeatCreationState>| state.map_or("none", SeatCreationState::key);
    let slot = slot.map(|slot| format!(" slot={slot}")).unwrap_or_default();
    format!(
        "CREATION transition seat={} cause={}{slot} from={} to={} issues={} marks={}",
        transition.seat,
        transition.cause.key(),
        state(transition.from),
        state(transition.to),
        transition.issues,
        transition.marks
    )
}

/// One `CREATION derived` line for a seat whose build the rules derived in full: the numbers a
/// player reads first.
fn derived_line(table: &CreationTable, seat: SeatId) -> Option<String> {
    let creation = table.seat(seat)?;
    let hero = creation.hero.as_ref()?;
    let Some(Derivation::Complete { sheet, marks }) = &creation.derivation else {
        return None;
    };
    let sheet = sheet.as_value();
    Some(format!(
        "CREATION derived seat={seat} hero={} hp={} ac={} initiative={} marks={}",
        hero.hero,
        sheet["hit_points"]["maximum"],
        sheet["armor_class"]["value"],
        sheet["initiative_modifier"]["value"],
        marks.len()
    ))
}

/// The hero the seat plays now, as the look studio started it: its id, name, species, class and
/// portrait. A build always resolves through this, so a seat that changed hero never reads the
/// old hero's build.
async fn hero_of(app: &AppState, seat: u64) -> Result<HeroStart, CreationRouteError> {
    Ok(seat_hero(app, seat).await?.0)
}

/// The hero the seat builds: its look is locked in. An unlocked hero is still in the look studio,
/// where its species and class are fixed, so no build step touches it.
async fn locked_hero_of(app: &AppState, seat: u64) -> Result<HeroStart, CreationRouteError> {
    match seat_hero(app, seat).await? {
        (hero, true) => Ok(hero),
        (_, false) => Err(CreationRouteError::NoHero { seat }),
    }
}

/// The seat's current hero, and whether the seat builds it in creation: its look is locked in and
/// the seat plays no character (a hero bound to a character skips creation).
async fn seat_hero(app: &AppState, seat: u64) -> Result<(HeroStart, bool), CreationRouteError> {
    let mut open = app.seats().open().await?;
    let books = open.books();
    let seat_record = books
        .record_at(seat)
        .ok_or(CreationRouteError::NoHero { seat })?;
    let plays = seat_record.persona.is_some();
    let hero = seat_record
        .hero
        .ok_or(CreationRouteError::NoHero { seat })?;
    let record = books
        .hero(hero)
        .ok_or(CreationRouteError::NoHero { seat })?;
    let builds = record.locked && !plays;
    let hero = HeroStart {
        hero: record.id,
        name: record.name.clone(),
        species: record.species.clone(),
        class: record.class.clone(),
        portrait: record.portrait.clone(),
        public_story: Vec::new(),
    };
    Ok((hero, builds))
}

/// Whether the table's lobby gathers now (before the first start, or again after play).
async fn lobby_gathers(app: &AppState, seat: u64) -> Result<bool, CreationRouteError> {
    let engine = app.engine().map_err(SeatError::from)?;
    let view = table::quiet_view(engine, seat).await?;
    Ok(table::is_gathering(&view))
}

/// How long a Start's claim on creation stands before a lobby that still gathers is taken to have
/// never committed it: far longer than the lobby's commit takes.
pub(crate) const CLAIM_LEASE_MS: u64 = 30_000;

/// The host's wall clock in milliseconds, for claims.
fn clock_ms() -> u64 {
    use crate::observe::WallClock;
    use df_table::ports::Clock;
    WallClock.now_ms()
}

/// Recovers a claim a Start left behind: when the lobby has moved on the claim ends (play has the
/// table); when it still gathers past the lease the lobby never committed, so the table is open
/// again. A claim inside its lease stands: its Start is still in flight.
fn recover_claim(
    table: &mut CreationTable,
    (gathering, now_ms): (bool, u64),
    lines: &mut Vec<String>,
) {
    if !table.is_claimed() {
        return;
    }
    if table.is_committed() {
        // The lobby committed and the scenario's launch is not recorded: the claim stays until a
        // Start launches it again (`start_committed`), so recovery never clears it silently.
        lines.push("CREATION claim_pending phase=launch".to_owned());
    } else if !gathering {
        table.end_claim();
        lines.push("CREATION claim_ended lobby=committed".to_owned());
    } else if table.claim_expired(now_ms, CLAIM_LEASE_MS) {
        table.cancel_start();
        lines.push("CREATION claim_recovered lobby=never_committed".to_owned());
    }
}

/// After a catalog migration every build is back to reviewing: the lobby's own Ready flags, which
/// creation does not hold, are taken back too, so no seat shows Ready for a build that is not.
/// The seats still to do are kept in the saved record (`CreationTable::lobby_pending`) until each
/// is verified not ready, so a restart resumes it (`reconcile_lobby` runs at every read and step).
/// A seat that submitted its build again since the migration has left that set (`submit`), so its
/// fresh Ready is never taken back; the set is read and the flags taken back under the seat
/// book's lock, where Submit writes its Ready.
pub(crate) async fn reconcile_lobby(app: &AppState) {
    let Ok(Some(table)) = store::load(app).await else {
        return;
    };
    if table.lobby_pending().is_empty() {
        return;
    }
    let Ok(engine) = app.engine() else {
        return;
    };
    let Ok(open) = app.seats().open().await else {
        return;
    };
    let Ok(Some(table)) = store::load(app).await else {
        return;
    };
    let pending: Vec<SeatId> = table.lobby_pending().iter().copied().collect();
    let mut settled = Vec::new();
    for seat in &pending {
        // Taken back, then read: the seat counts as settled only when the lobby no longer shows
        // it ready, whatever the action answered.
        if matches!(table::take_ready_back(engine, seat.get()).await, Ok(true)) {
            settled.push(*seat);
        }
    }
    drop(open);
    app.record_line(format!(
        "CREATION lobby_unreadied after=catalog_migration settled={} complete={}",
        settled.len(),
        settled.len() == pending.len()
    ));
    if settled.is_empty() {
        return;
    }
    let cleared = store::change(app, move |table| {
        let mut table = table.ok_or(CreationRouteError::NotOpen)?;
        for seat in settled {
            table.settle_lobby(seat);
        }
        Ok((table, ()))
    })
    .await;
    if let Err(error) = cleared {
        app.record_line(format!("CREATION release_failed error={}", error.key()));
    }
}

/// The lines of a step: each transition, then the derived numbers of the seat.
struct Logged<T> {
    lines: Vec<String>,
    answer: T,
}

fn write_lines<T>(app: &AppState, logged: Logged<T>) -> T {
    for line in logged.lines {
        app.record_line(line);
    }
    logged.answer
}

/// The table with `seat` building `hero`: made for the first seat; opened for the next start when
/// the lobby gathers again after play (every finished build kept by its hero); the seat taking up
/// `hero`'s build (kept as it was left, or begun and filled anew), the old hero's build kept.
pub(super) fn ensure(
    table: Option<CreationTable>,
    seat: SeatId,
    hero: HeroStart,
    (gathering, now_ms): (bool, u64),
    lines: &mut Vec<String>,
) -> Result<CreationTable, CreationError> {
    let mut table = match table {
        Some(table) => table,
        None => CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(seat)]))?,
    };
    recover_claim(&mut table, (gathering, now_ms), lines);
    if gathering && table.reopen_for_next() {
        lines.push("CREATION reopened for the next start".to_owned());
        // The builds kept from the last day were derived by the rules of that day: derive them
        // again, so none is taken up Ready with a sheet the rules no longer give.
        let moved = table.revalidate(&HeroRules);
        lines.push(format!("CREATION revalidated moved_back={moved}"));
    }
    if let Some((moved, fresh)) = table.take_up(seat, hero, &HeroRules)? {
        lines.push(transition_line(&moved, None));
        if fresh {
            lines.push(transition_line(
                &table.fill(seat, &HeroRules, &mut picker())?,
                None,
            ));
        }
    }
    Ok(table)
}

/// A choice of index drawn from the host's system entropy.
fn picker() -> impl FnMut(usize) -> usize {
    let mut entropy = SystemEntropy::new();
    move |count: usize| {
        let count = u64::try_from(count).unwrap_or(u64::MAX).max(1);
        usize::try_from(entropy.next_u64() % count).unwrap_or(0)
    }
}

/// Runs `step` on the seat's table (its current hero's build taken up first) and saves it; answers
/// the seat's view.
async fn step(
    app: &AppState,
    seat: u64,
    step: impl FnOnce(&mut CreationTable, SeatId, &mut Vec<String>) -> Result<(), CreationError>
    + Send
    + 'static,
) -> Result<CreationView, CreationRouteError> {
    step_for(app, seat, None, step).await
}

/// `step` for the hero `expected` when given: a seat that plays another hero now is refused
/// (`KitNotGiven { reason: "hero_changed" }`), so a step never lands on a hero it was not made for.
async fn step_for(
    app: &AppState,
    seat: u64,
    expected: Option<u64>,
    step: impl FnOnce(&mut CreationTable, SeatId, &mut Vec<String>) -> Result<(), CreationError>
    + Send
    + 'static,
) -> Result<CreationView, CreationRouteError> {
    let hero = locked_hero_of(app, seat).await?;
    if expected.is_some_and(|expected| expected != hero.hero) {
        return Err(CreationRouteError::KitNotGiven {
            reason: "hero_changed".to_owned(),
        });
    }
    let gathering = lobby_gathers(app, seat).await?;
    let logged = store::change(app, move |table| {
        let seat = SeatId::new(seat);
        let mut lines = Vec::new();
        let mut table = ensure(table, seat, hero, (gathering, clock_ms()), &mut lines)?;
        step(&mut table, seat, &mut lines)?;
        lines.extend(derived_line(&table, seat));
        let answer = creation_view(table.seat(seat));
        Ok((table, Logged { lines, answer }))
    })
    .await?;
    reconcile_lobby(app).await;
    Ok(write_lines(app, logged))
}

/// The seat's build as its phone is shown it: its current hero's, while creation is open for it.
/// A seat whose hero has no build at the seat yet (a new or changed hero, the next start) reads
/// as not begun, and its phone begins it.
pub(crate) async fn view(app: &AppState, seat: u64) -> Result<CreationView, CreationRouteError> {
    let hero = match hero_of(app, seat).await {
        Ok(hero) => hero,
        Err(CreationRouteError::NoHero { .. }) => return Ok(creation_view(None)),
        Err(error) => return Err(error),
    };
    let gathering = lobby_gathers(app, seat).await?;
    let table = store::load(app).await?;
    // A read that migrated the record leaves the lobby's flags stale until they are taken back.
    reconcile_lobby(app).await;
    Ok(creation_view(table.as_ref().and_then(|table| {
        if table.is_started() && gathering {
            return None;
        }
        table.seat(SeatId::new(seat)).filter(|creation| {
            creation
                .hero
                .as_ref()
                .is_some_and(|known| known.hero == hero.hero)
        })
    })))
}

/// Sets and clears the picks of `choose`, then fills the rest ("random unless chosen"). With
/// nothing in it, it begins the seat's build.
pub(crate) async fn choose(
    app: &AppState,
    seat: u64,
    choose: BuildChoose,
) -> Result<CreationView, CreationRouteError> {
    step(app, seat, move |table, seat, lines| {
        for pick in &choose.picks {
            let moved = table.choose(seat, &pick.slot, &pick.option, &HeroRules)?;
            lines.push(transition_line(&moved, Some(&pick.slot)));
        }
        for slot in &choose.clear {
            lines.push(transition_line(
                &table.clear(seat, slot, &HeroRules)?,
                Some(slot),
            ));
        }
        if !choose.picks.is_empty() || !choose.clear.is_empty() {
            lines.push(transition_line(
                &table.fill(seat, &HeroRules, &mut picker())?,
                None,
            ));
        }
        Ok(())
    })
    .await
}

/// "Surprise me": a new build from the hero's species and class.
pub(crate) async fn surprise(
    app: &AppState,
    seat: u64,
) -> Result<CreationView, CreationRouteError> {
    step(app, seat, |table, seat, lines| {
        let moved = table.surprise(seat, &HeroRules, &mut picker())?;
        lines.push(transition_line(&moved, None));
        Ok(())
    })
    .await
}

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
        Err(CreationRouteError::NoHero { .. }) => false,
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
pub(super) async fn claim_start_with(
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

/// Every seat as the TV sees it.
pub(crate) async fn table(app: &AppState) -> Result<TableView, CreationRouteError> {
    let table = store::load(app).await?.ok_or(CreationRouteError::NotOpen)?;
    Ok(TableView {
        started: table.is_started(),
        seats: table
            .public_seats()
            .into_iter()
            .map(|seat| PublicSeatView {
                seat: seat.seat.get(),
                name: seat.name,
                state: seat.state,
            })
            .collect(),
    })
}

/// The derived sheet of the hero the seat plays now, in the shape the check judge reads, for the
/// sheet file: that hero's build, never another hero's that sat there before.
pub(crate) async fn sheet_file(
    app: &AppState,
    seat: u64,
) -> Result<serde_json::Value, CreationRouteError> {
    let hero = hero_of(app, seat).await?;
    let table = store::load(app).await?.ok_or(CreationRouteError::NotOpen)?;
    match table
        .build_of(hero.hero)
        .and_then(|build| build.derivation.as_ref())
    {
        Some(Derivation::Complete { sheet, .. }) => Ok(sheet.as_value().clone()),
        Some(Derivation::Incomplete { issues }) => Err(CreationRouteError::BuildIncomplete {
            seat,
            issues: issues.len(),
        }),
        None => Err(CreationRouteError::BuildIncomplete { seat, issues: 0 }),
    }
}

/// The sheet of the hero the seat plays now, as its phone's Hero and Roll pages show it; none for
/// a seat with no hero, or whose hero has no legal build.
pub(crate) async fn hero_sheet(
    app: &AppState,
    seat: u64,
) -> Result<Option<HeroSheetView>, CreationRouteError> {
    let hero = match hero_of(app, seat).await {
        Ok(hero) => hero,
        Err(CreationRouteError::NoHero { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let table = store::load(app).await?;
    let live = vitals::hero_vitals(app, hero.hero).await?;
    Ok(table
        .as_ref()
        .and_then(|table| table.build_of(hero.hero))
        .and_then(|build| HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok())
        .map(|sheet| with_vitals(sheet_view(&sheet), live.as_ref())))
}

/// A creation refusal as a seat route's: a record that could not be kept is the seat books'
/// storage refusal; anything else did not apply.
pub(crate) fn seat_error(error: CreationRouteError) -> SeatError {
    match error {
        CreationRouteError::Storage { cause } => SeatError::Storage { cause },
        CreationRouteError::Seat(error) => error,
        _ => SeatError::NotApplied,
    }
}

/// What the TV's party card shows of a hero built in creation: its live Hit Points and its Armor
/// Class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeroSheetSummary {
    pub hero_id: u64,
    pub max_hp: u32,
    /// The hero's live Hit Points (`hero_vitals`).
    pub current_hp: u32,
    pub temp_hp: u32,
    pub armor_class: i16,
    /// The final Strength score, for carrying capacity (SRD p. 178, Carrying Capacity).
    pub strength: u8,
    /// The hero's size; none for a species with no admitted source.
    pub size: Option<SpeciesSize>,
}

/// The summary of the hero whose character id is `character` (`hero-<id>`, the id its sheet
/// carries); none when no seat built that hero, or its build is not legal yet. Read-only.
pub async fn hero_summary(
    app: &AppState,
    character: &str,
) -> Result<Option<HeroSheetSummary>, CreationRouteError> {
    let table = store::load(app).await?;
    let Some(mut summary) = table.and_then(|table| summary_of(&table, character)) else {
        return Ok(None);
    };
    if let Some(live) = vitals::hero_vitals(app, summary.hero_id).await? {
        summary.current_hp = live.current_hp;
        summary.temp_hp = live.temp_hp;
    }
    Ok(Some(summary))
}

/// The summary of the hero of `table` whose character id is `character`, whole (its live vitals
/// are `hero_vitals`').
pub(super) fn summary_of(table: &CreationTable, character: &str) -> Option<HeroSheetSummary> {
    table.builds().find_map(|creation| {
        let hero = creation.hero.as_ref()?;
        if super::rules::sheet_id(hero.hero) != character {
            return None;
        }
        let sheet = HeroRules::sheet(hero, &creation.draft).ok()?;
        Some(HeroSheetSummary {
            hero_id: hero.hero,
            max_hp: sheet.hit_points.maximum,
            current_hp: sheet.hit_points.maximum,
            temp_hp: 0,
            armor_class: sheet.armor_class.value,
            strength: sheet.ability_scores.strength,
            size: sheet.size.and_then(SpeciesSize::from_key),
        })
    })
}
