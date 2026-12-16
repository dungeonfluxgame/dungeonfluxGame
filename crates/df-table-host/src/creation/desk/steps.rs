//! Core creation desk step execution, hero/lobby lookup, claim lease recovery, catalog-migration
//! lobby reconciliation, and the `view`/`choose`/`surprise`/`seed_starter_build` entry points.

#[cfg(feature = "dev-surfaces")]
use std::sync::Arc;

use df_playground::pages::creation::{BuildChoose, CreationView};
use df_table::creation::{
    CreationError, CreationTable, CreationTransition, Derivation, HeroStart, SeatCreationState,
};
use df_table::identity::SeatId;
use df_table::machine::{CarryItem, Entry};

use crate::adapters::{EntropySource, SystemEntropy};
use crate::creation::request::CreationRouteError;
use crate::creation::rules::HeroRules;
use crate::creation::store;
use crate::creation::view::creation_view;
#[cfg(feature = "dev-surfaces")]
use crate::creation::vitals;
use crate::seat::request::SeatError;
use crate::seat::table;
use crate::state::AppState;

use super::reconcile::apply_choose;
use super::sheets::hero_meta;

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
pub(super) async fn hero_of(app: &AppState, seat: u64) -> Result<HeroStart, CreationRouteError> {
    Ok(seat_hero(app, seat).await?.0)
}

/// The hero the seat builds: its look is locked in. An unlocked hero is still in the look studio,
/// where its species and class are fixed, so no build step touches it.
pub(super) async fn locked_hero_of(
    app: &AppState,
    seat: u64,
) -> Result<HeroStart, CreationRouteError> {
    match seat_hero(app, seat).await? {
        (hero, true) => Ok(hero),
        (_, false) => Err(CreationRouteError::NoHero { seat }),
    }
}

/// The seat's current hero, and whether the seat builds it in creation: its look is locked in and
/// the seat plays no character (a hero bound to a character skips creation).
pub(super) async fn seat_hero(
    app: &AppState,
    seat: u64,
) -> Result<(HeroStart, bool), CreationRouteError> {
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
        portrait: record
            .pack
            .headshot
            .picture()
            .map(str::to_owned)
            .or_else(|| record.portrait.clone()),
        public_story: record.backstory.public_story_lines(),
    };
    Ok((hero, builds))
}

/// Whether the table's lobby gathers now (before the first start, or again after play).
pub(super) async fn lobby_gathers(app: &AppState, seat: u64) -> Result<bool, CreationRouteError> {
    let engine = app.engine().map_err(SeatError::from)?;
    let view = table::quiet_view(engine, seat).await?;
    Ok(table::is_gathering(&view))
}

/// How long a Start's claim on creation stands before a lobby that still gathers is taken to have
/// never committed it: far longer than the lobby's commit takes.
pub(crate) const CLAIM_LEASE_MS: u64 = 30_000;

/// The host's wall clock in milliseconds, for claims.
pub(super) fn clock_ms() -> u64 {
    use crate::observe::WallClock;
    use df_table::ports::Clock;
    WallClock.now_ms()
}

/// Recovers a claim a Start left behind: when the lobby has moved on the claim ends (play has the
/// table); when it still gathers past the lease the lobby never committed, so the table is open
/// again. A claim inside its lease stands: its Start is still in flight.
pub(super) fn recover_claim(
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
pub(in crate::creation) fn ensure(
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
pub(crate) fn picker() -> impl FnMut(usize) -> usize {
    let mut entropy = SystemEntropy::new();
    move |count: usize| {
        let count = u64::try_from(count).unwrap_or(u64::MAX).max(1);
        usize::try_from(entropy.next_u64() % count).unwrap_or(0)
    }
}

/// Runs `step` on the seat's table (its current hero's build taken up first) and saves it; answers
/// the seat's view.
pub(super) async fn step(
    app: &AppState,
    seat: u64,
    step: impl FnOnce(&mut CreationTable, SeatId, &mut Vec<String>) -> Result<(), CreationError>
    + Send
    + 'static,
) -> Result<CreationView, CreationRouteError> {
    step_for(app, seat, None, step).await
}

/// Populates portrait, backstory, revision, account link, and generated photo/ref-sheet pack on
/// `view` (and its derived sheet when present) so every creation route returns the same complete
/// snapshot.
async fn enrich_view(app: &AppState, hero: &HeroStart, view: &mut CreationView) {
    if let (Some(view_hero), Some(portrait)) = (view.hero.as_mut(), hero.portrait.as_ref()) {
        view_hero.portrait = Some(portrait.clone());
    }
    let meta = hero_meta(app, hero.hero).await;
    if let Some(sheet) = view.sheet.as_mut() {
        sheet.backstory = meta.backstory.clone();
        sheet.base_backstory = meta.base_backstory.clone();
        sheet.revision = meta.revision;
        sheet.account_id = meta.account_id.clone();
        sheet.pack = meta.pack.clone();
    }
    view.backstory = meta.backstory;
    view.base_backstory = meta.base_backstory;
    view.revision = meta.revision;
    view.account_id = meta.account_id;
    view.pack = meta.pack;
}

/// `step` for the hero `expected` when given: a seat that plays another hero now is refused
/// (`KitNotGiven { reason: "hero_changed" }`), so a step never lands on a hero it was not made for.
pub(super) async fn step_for(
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
    let hero_for_step = hero.clone();
    let gathering = lobby_gathers(app, seat).await?;
    let logged = store::change(app, move |table| {
        let seat = SeatId::new(seat);
        let mut lines = Vec::new();
        let mut table = ensure(
            table,
            seat,
            hero_for_step,
            (gathering, clock_ms()),
            &mut lines,
        )?;
        step(&mut table, seat, &mut lines)?;
        lines.extend(derived_line(&table, seat));
        let answer = creation_view(table.seat(seat));
        Ok((table, Logged { lines, answer }))
    })
    .await?;
    reconcile_lobby(app).await;
    let mut answer = write_lines(app, logged);
    enrich_view(app, &hero, &mut answer).await;
    Ok(answer)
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
    let mut view = creation_view(table.as_ref().and_then(|table| {
        if table.is_started() && gathering {
            return None;
        }
        table.seat(SeatId::new(seat)).filter(|creation| {
            creation
                .hero
                .as_ref()
                .is_some_and(|known| known.hero == hero.hero)
        })
    }));
    enrich_view(app, &hero, &mut view).await;
    Ok(view)
}

/// Sets and clears the picks of `choose`, then fills the rest ("random unless chosen"). With
/// nothing in it, it begins the seat's build.
pub(crate) async fn choose(
    app: &AppState,
    seat: u64,
    choose: BuildChoose,
) -> Result<CreationView, CreationRouteError> {
    step(app, seat, move |table, seat, lines| {
        apply_choose(table, seat, &choose, lines)
    })
    .await
}

/// Pre-builds and stores a complete `Ready` 2024 5e sheet, vitals, and starting kit for a shared
/// starter hero so guests on a fresh setup can pick it and ready up immediately.
#[cfg(feature = "dev-surfaces")]
pub(crate) async fn seed_starter_build(
    app: &Arc<AppState>,
    hero: HeroStart,
) -> Result<(), CreationRouteError> {
    let hero_id = hero.hero;
    let seeded = store::change(app, move |record| {
        let mut table = match record {
            Some(table) => table,
            None => CreationTable::enter(&Entry::carrying(vec![CarryItem::Seat(SeatId::new(1))]))?,
        };
        let inserted = table.seed_ready(hero, &HeroRules, &mut picker())?;
        Ok((table, inserted))
    })
    .await?;
    if seeded {
        vitals::submitted(app, hero_id).await?;
        let _ = vitals::give_kit(app, hero_id).await?;
    }
    Ok(())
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

/// A creation refusal as a seat route's: a record that could not be kept is the seat books'
/// storage refusal; anything else did not apply.
pub(crate) fn seat_error(error: CreationRouteError) -> SeatError {
    match error {
        CreationRouteError::Storage { cause } => SeatError::Storage { cause },
        CreationRouteError::Seat(error) => error,
        _ => SeatError::NotApplied,
    }
}
