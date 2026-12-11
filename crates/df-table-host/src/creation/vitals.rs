//! A built hero's live state, the one owner of it: its vitals (current and temporary Hit Points,
//! Hit Point Dice left, limited feature uses, spell slots left), changed only through
//! `apply_vitals` with the rules' checks (`df_rules::hero::HeroVitals::apply`), and its starting
//! equipment put into its inventory once (`give_kit`).
//!
//! A hero's vitals start whole from its finished build and are kept by hero id in
//! `players/hero-states.json`, so they follow the hero across seats and days. Kept vitals of
//! another build of the hero (other maxima or slots) give way to the build's whole ones. Every
//! change writes one `HERO vitals hero= hp= temp= hit_dice= [slots_<level>=] change=` line; the
//! kit one `CREATION kit_given` or `CREATION kit_waits` line. Never does: roll a die (a Hit Point
//! Die's face arrives in the change), or change a hero no seat has built.
use std::sync::Arc;

use df_rules::coins::Denomination;
use df_rules::hero::{HeroVitals, StartingItem, VitalsChange, starting_kit};
use df_rules::srd_equipment_prices::equipment;
use df_table::creation::{CreationTable, Derivation};

use super::request::CreationRouteError;
use super::rules::{HeroRules, sheet_id};
use super::store::{self, HeroState, HeroStates};
use crate::blocking::run_blocking;
use crate::state::AppState;
use crate::world::book::WorldCommitError;
use crate::world::document::{WorldDelta, WorldDocument};
use crate::world::inventory::routes::held_items;
use crate::world::inventory::{Inventory, OwnerKind, gain_starting_coins, receive};
use crate::world::{InventoryChange, InventoryError, InventoryItem, ItemUse, change_own};

/// The vitals of hero `hero` fresh from its finished build; none when no seat built it.
fn fresh(table: Option<&CreationTable>, hero: u64) -> Option<HeroVitals> {
    let build = table?.build_of(hero)?;
    let sheet = HeroRules::sheet(build.hero.as_ref()?, &build.draft).ok()?;
    Some(HeroVitals::fresh(&sheet))
}

fn vitals_line(hero: u64, vitals: &HeroVitals, change: &str) -> String {
    let slots = vitals
        .spell_slots
        .iter()
        .map(|slots| format!(" slots_{}={}/{}", slots.level, slots.left, slots.maximum))
        .collect::<String>();
    format!(
        "HERO vitals hero={hero} hp={}/{} temp={} hit_dice={}/{}{slots} change={change}",
        vitals.current_hp, vitals.max_hp, vitals.temp_hp, vitals.hit_dice_left, vitals.hit_dice_max
    )
}

/// The vitals kept for a hero when they belong to its build as it stands; whole from the build
/// when nothing kept them or they belong to another build of it (other maxima, other slots).
fn current(kept: Option<&HeroVitals>, whole: Option<HeroVitals>) -> Option<HeroVitals> {
    match (kept, whole) {
        (Some(kept), Some(whole)) if !kept.fits(&whole) => Some(whole),
        (Some(kept), _) => Some(kept.clone()),
        (None, whole) => whole,
    }
}

/// Computes live vitals for `hero` from already-loaded `heroes` and `table` snapshots.
pub(super) fn hero_vitals_from(
    heroes: &HeroStates,
    table: Option<&CreationTable>,
    hero: u64,
) -> Option<HeroVitals> {
    current(
        heroes.get(&hero).map(|state| &state.vitals),
        fresh(table, hero),
    )
}

/// The live vitals of hero `hero`: as kept, or whole from its finished build when nothing has
/// changed them yet; none for a hero no seat has built.
pub async fn hero_vitals(
    app: &AppState,
    hero: u64,
) -> Result<Option<HeroVitals>, CreationRouteError> {
    let (table, heroes) = store::load_both(app).await?;
    Ok(hero_vitals_from(&heroes, table.as_ref(), hero))
}

/// Applies `change` to hero `hero`'s vitals, checked by the rules, and keeps them; answers the
/// vitals after it. Refused, with nothing changed, for a hero no seat has built or a change the
/// rules refuse.
pub async fn apply_vitals(
    app: &AppState,
    hero: u64,
    change: VitalsChange,
) -> Result<HeroVitals, CreationRouteError> {
    let key = change.key();
    let after = store::change_heroes(app, move |heroes, table| {
        let before = current(
            heroes.get(&hero).map(|state| &state.vitals),
            fresh(table, hero),
        )
        .ok_or(CreationRouteError::UnknownHero { hero })?;
        let after = before
            .apply(&change)
            .map_err(|cause| CreationRouteError::InvalidVitals { cause })?;
        heroes
            .entry(hero)
            .and_modify(|state| state.vitals = after.clone())
            .or_insert_with(|| HeroState {
                vitals: after.clone(),
                kit_given: false,
                kit_key: None,
                kit_pending: false,
                kit_bag: None,
            });
        Ok(after)
    })
    .await?;
    app.record_line(vitals_line(hero, &after, key));
    Ok(after)
}

/// Restores `vitals` for `hero` when continuing a saved adventure (kept only when they still fit
/// the hero's build, or stored directly if no build exists yet).
pub(crate) async fn restore_vitals(
    app: &AppState,
    hero: u64,
    vitals: HeroVitals,
) -> Result<(), CreationRouteError> {
    let saved = vitals.clone();
    store::change_heroes(app, move |heroes, table| {
        let chosen = match fresh(table, hero) {
            Some(whole) if !saved.fits(&whole) => whole,
            _ => saved,
        };
        heroes
            .entry(hero)
            .and_modify(|state| state.vitals = chosen.clone())
            .or_insert_with(|| HeroState {
                vitals: chosen.clone(),
                kit_given: true,
                kit_key: None,
                kit_pending: false,
                kit_bag: None,
            });
        Ok(())
    })
    .await?;
    app.record_line(vitals_line(hero, &vitals, "resume"));
    Ok(())
}

/// A hero's build was submitted: its vitals start whole when the build's numbers changed (a new
/// or rebuilt hero); vitals the same build already had are kept.
pub(super) fn settle_vitals(heroes: &mut HeroStates, table: &CreationTable, hero: u64) -> bool {
    let Some(whole) = fresh(Some(table), hero) else {
        return false;
    };
    match heroes.get_mut(&hero) {
        Some(state) if state.vitals.fits(&whole) => false,
        Some(state) => {
            state.vitals = whole;
            true
        }
        None => {
            heroes.insert(
                hero,
                HeroState {
                    vitals: whole,
                    kit_given: false,
                    kit_key: None,
                    kit_pending: false,
                    kit_bag: None,
                },
            );
            true
        }
    }
}

/// The vitals of the submitted build, kept: whole for a new or rebuilt hero.
pub(super) async fn submitted(app: &AppState, hero: u64) -> Result<(), CreationRouteError> {
    let reset = store::change_heroes(app, move |heroes, table| {
        let Some(table) = table else {
            return Ok(None);
        };
        Ok(settle_vitals(heroes, table, hero)
            .then(|| heroes.get(&hero).map(|state| state.vitals.clone()))
            .flatten())
    })
    .await?;
    if let Some(vitals) = reset {
        app.record_line(vitals_line(hero, &vitals, "whole"));
    }
    Ok(())
}

/// What handing a hero its starting kit came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KitOutcome {
    /// The kit and its gold went into the hero's inventory now.
    Given,
    /// The kit was given before: nothing is given twice.
    AlreadyGiven,
    /// Nothing was given yet, for this reason key (`no_inventory`, `no_build`, `incomplete`,
    /// `no_kit`, or the inventory's refusal); it is given at the next submit or start.
    Waits(String),
}

/// Puts hero `hero`'s starting equipment into its inventory (`hero-<id>`), once for this kit: a
/// bag that holds nothing but its kit is emptied first (`reset_owner`, which also makes an owner
/// not made yet); a bag holding the hero's own things is never emptied, and a changed kit is then
/// refused (`CreationRouteError::GearKept`, see `keep_bag`). Then each item
/// goes in through the world inventory's `receive` (`put_kit`), priced from the SRD catalog. Its
/// gold arrives as gold pieces (`gain_starting_coins`), which carrying capacity never refuses (SRD
/// 5.2.1 p. 15); a failure of the inventory makes the kit wait (`CREATION kit_waits`), and the
/// recorded kit is cleared with the bag, so a retry gives it again whole.
pub(crate) async fn give_kit(
    app: &Arc<AppState>,
    hero: u64,
) -> Result<KitOutcome, CreationRouteError> {
    hand_out_kit(app, hero, false).await
}

/// Puts hero `hero`'s starting equipment and gold into its bag whether or not this kit was given
/// before: a Start is a fresh journey, so the same run started twice gives the same bag
/// (`planning/town-to-tomb.md` part C). The bag is emptied inside the hand-out, as [`give_kit`].
pub(crate) async fn give_kit_again(
    app: &Arc<AppState>,
    hero: u64,
) -> Result<KitOutcome, CreationRouteError> {
    hand_out_kit(app, hero, true).await
}

/// One hand-out at a time: a reopen and a resubmit can never interleave two of them, so a bag is
/// never reset between another's items.
static KIT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether the kit last given to `hero` is the kit of its build as it stands now: both read from
/// the saved records, so a Ready is only ever attached to a build whose equipment was delivered.
pub(super) async fn kit_matches(app: &AppState, hero: u64) -> Result<bool, CreationRouteError> {
    let table = store::load(app).await?;
    let heroes = store::load_heroes(app).await?;
    let Some(build) = table.as_ref().and_then(|table| table.build_of(hero)) else {
        return Ok(false);
    };
    let Ok(kit) = starting_kit(build.draft.picks()) else {
        return Ok(false);
    };
    Ok(heroes.get(&hero).is_some_and(|state| {
        state.kit_given && state.kit_key.as_deref() == Some(kit_key(&kit).as_str())
    }))
}

/// What the starting equipment is, as one key: its items and its gold.
fn kit_key(kit: &df_rules::hero::StartingKit) -> String {
    let items: Vec<String> = kit
        .items
        .iter()
        .map(|item| format!("{}x{}", item.id, item.count))
        .collect();
    format!("{}|{}", items.join(","), kit.gold_gp)
}

/// A changed kit is not handed out over a bag holding the hero's own things (gear or coins it
/// gained, spent or used since its kit), which a hand-out never takes away: one
/// `CREATION kit_waits hero= reason=bag_in_use` line, and `GearKept`.
fn gear_kept(app: &AppState, hero: u64) -> CreationRouteError {
    app.record_line(format!("CREATION kit_waits hero={hero} reason=bag_in_use"));
    CreationRouteError::GearKept { hero }
}

/// Whether the hero's bag, holding `held` now, holds nothing but its kit, so a hand-out may empty
/// it: an empty bag, a hand-out that began and did not end (the bag holds part of it), or the bag
/// exactly as the last hand-out left it.
fn kit_only(state: Option<&HeroState>, held: &[InventoryItem]) -> bool {
    held.is_empty()
        || state.is_some_and(|state| {
            state.kit_pending || state.kit_bag.as_deref().is_some_and(|bag| bag == held)
        })
}

/// A hero whose bag holds its own things keeps it whole. A kit recorded as given before the kit
/// was recorded (no key, no bag) was this build's: it is recorded as given, and nothing is taken.
/// Otherwise the changed kit is refused (`GearKept`), and the player keeps the equipment they
/// began with.
async fn keep_bag(
    app: &AppState,
    hero: u64,
    state: Option<&HeroState>,
    key: String,
) -> Result<KitOutcome, CreationRouteError> {
    let unrecorded = state
        .is_some_and(|state| state.kit_given && state.kit_key.is_none() && state.kit_bag.is_none());
    if !unrecorded {
        return Err(gear_kept(app, hero));
    }
    store::change_heroes(app, move |heroes, _| {
        if let Some(state) = heroes.get_mut(&hero) {
            state.kit_key = Some(key);
        }
        Ok(())
    })
    .await?;
    app.record_line(format!(
        "CREATION kit_kept hero={hero} reason=recorded_before"
    ));
    Ok(KitOutcome::AlreadyGiven)
}

/// Puts back the kit record a hand-out cleared, when the bag changed before it was emptied and the
/// hand-out did not go on.
async fn restore_kit_record(
    app: &AppState,
    hero: u64,
    before: Option<HeroState>,
) -> Result<(), CreationRouteError> {
    store::change_heroes(app, move |heroes, _| {
        if let (Some(state), Some(before)) = (heroes.get_mut(&hero), before) {
            state.kit_given = before.kit_given;
            state.kit_key = before.kit_key;
            state.kit_bag = before.kit_bag;
            state.kit_pending = before.kit_pending;
        }
        Ok(())
    })
    .await
}

/// The hand-out of [`give_kit`] and [`give_kit_again`]; `again` gives it whether or not this very
/// kit was given before.
async fn hand_out_kit(
    app: &Arc<AppState>,
    hero: u64,
    again: bool,
) -> Result<KitOutcome, CreationRouteError> {
    let _one_at_a_time = KIT_LOCK.lock().await;
    hand_out_kit_locked(app, hero, again).await
}

/// Runs [`hand_out_kit`] with [`KIT_LOCK`] already held by the caller.
async fn hand_out_kit_locked(
    app: &Arc<AppState>,
    hero: u64,
    again: bool,
) -> Result<KitOutcome, CreationRouteError> {
    let table = store::load(app).await?;
    let waits = |reason: &str| Ok(KitOutcome::Waits(reason.to_owned()));
    let Some(build) = table.as_ref().and_then(|table| table.build_of(hero)) else {
        return waits("no_build");
    };
    if !matches!(build.derivation, Some(Derivation::Complete { .. })) {
        return waits("incomplete");
    }
    let Ok(kit) = starting_kit(build.draft.picks()) else {
        return waits("no_kit");
    };
    let key = kit_key(&kit);
    let before = store::load_heroes(app).await?.get(&hero).cloned();
    let owner = sheet_id(hero);
    if !again
        && before
            .as_ref()
            .is_some_and(|state| state.kit_given && state.kit_key.as_deref() == Some(key.as_str()))
        && app.world_book().snapshot().inventories.contains_key(&owner)
    {
        return Ok(KitOutcome::AlreadyGiven);
    }
    let held = match held_items(app, &owner).await {
        Ok(held) => held,
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_waits hero={hero} reason={}",
                error.key()
            ));
            return waits(error.key());
        }
    };
    if !again && !kit_only(before.as_ref(), &held) {
        return keep_bag(app, hero, before.as_ref(), key).await;
    }
    // What was recorded as given stops holding BEFORE the bag is touched, and the hand-out is
    // marked begun: a stop between here and the end leaves a bag of part of this kit, which the
    // retry empties again, never a bag marked complete.
    store::change_heroes(app, move |heroes, table| {
        if let Some(table) = table
            && !heroes.contains_key(&hero)
        {
            settle_vitals(heroes, table, hero);
        }
        if let Some(state) = heroes.get_mut(&hero) {
            state.kit_given = false;
            state.kit_key = None;
            state.kit_bag = None;
            state.kit_pending = true;
        }
        Ok(())
    })
    .await?;
    // Every attempt starts from an empty bag that held nothing but the kit: a retry after a partial
    // failure never repeats an item, and an owner not made yet is made (`reset_owner`). A bag
    // changed since it was read is not emptied.
    let read = held.clone();
    let reset = crate::world::inventory::routes::reset_owner(
        app,
        &owner,
        crate::world::inventory::OwnerKind::Character,
        move |now| again || now.is_empty() || now == read.as_slice(),
    )
    .await;
    match reset {
        Ok(true) => {}
        Ok(false) => {
            restore_kit_record(app, hero, before).await?;
            return Err(gear_kept(app, hero));
        }
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_waits hero={hero} reason={}",
                error.key()
            ));
            return waits(error.key());
        }
    }
    let given = put_kit(app, &owner, kit.items.clone()).await;
    match given {
        Ok(Some(count)) => {
            // Gold the inventory refuses leaves the kit not given: the next attempt starts over.
            if let Err(error) = give_gold(app, &owner, kit.gold_gp).await {
                app.record_line(format!(
                    "CREATION kit_waits hero={hero} reason=gold_refused cause={}",
                    error.key()
                ));
                return waits("gold_refused");
            }
            // The bag as this hand-out left it: while it stays so, it holds nothing but the kit.
            // One that cannot be read is not recorded, so a later kit never replaces it.
            let bag = held_items(app, &owner).await.ok();
            store::change_heroes(app, move |heroes, table| {
                if let Some(table) = table
                    && !heroes.contains_key(&hero)
                {
                    settle_vitals(heroes, table, hero);
                }
                if let Some(state) = heroes.get_mut(&hero) {
                    state.kit_given = true;
                    state.kit_key = Some(key);
                    state.kit_pending = false;
                    state.kit_bag = bag;
                }
                Ok(())
            })
            .await?;
            app.record_line(format!(
                "CREATION kit_given hero={hero} items={count} gold_gp={}",
                kit.gold_gp
            ));
            Ok(KitOutcome::Given)
        }
        Ok(None) => {
            app.record_line(format!(
                "CREATION kit_waits hero={hero} reason=no_inventory"
            ));
            waits("no_inventory")
        }
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_waits hero={hero} reason={}",
                error.key()
            ));
            waits(error.key())
        }
    }
}

/// Why a starting item is received, as its look and its `INVENTORY` line name it.
const KIT_WHY: &str = "from the hero's starting equipment";

/// Puts each starting item into `owner`'s inventory through the inventory's `receive`, containers
/// first (a quiver takes the arrows after it): a pack arrives as its contents in its backpack,
/// the rest carried; goods go in the containers that hold them. An item the SRD catalog does not
/// list (a generic Holy Symbol, a chosen tool), or one `receive` turns away for its load or an
/// unknown carrying capacity, is added as it is and carried: the rules give a hero its
/// starting equipment whole. Answers how many items went in; none when the inventory is not made.
async fn put_kit(
    app: &Arc<AppState>,
    owner: &str,
    mut items: Vec<StartingItem>,
) -> Result<Option<usize>, InventoryError> {
    items.sort_by_key(|item| !equipment(&item.id).is_some_and(|entry| entry.capacity.is_some()));
    for item in &items {
        if equipment(&item.id).is_none() {
            add_carried(app, owner, item).await?;
            continue;
        }
        match receive(app, owner, &item.id, u64::from(item.count), KIT_WHY).await {
            Ok(_) => {}
            Err(InventoryError::UnknownOwner { .. }) => return Ok(None),
            Err(
                InventoryError::NotInCatalog { .. }
                | InventoryError::OverCapacity { .. }
                | InventoryError::NoCarryingCapacity { .. },
            ) => add_carried(app, owner, item).await?,
            Err(error) => return Err(error),
        }
    }
    Ok(Some(items.len()))
}

/// Gives `owner` the kit's `gold_gp` as gold pieces (SRD 5.2.1 p. 89) through the inventory's
/// one coin gain; nothing for a kit with no gold.
async fn give_gold(app: &Arc<AppState>, owner: &str, gold_gp: u32) -> Result<(), InventoryError> {
    if gold_gp == 0 {
        return Ok(());
    }
    gain_starting_coins(app, owner, Denomination::Gp, u64::from(gold_gp), KIT_WHY)
        .await
        .map(|_| ())
}

/// Adds `item` to `owner`'s inventory as it is, carried in no container.
async fn add_carried(
    app: &Arc<AppState>,
    owner: &str,
    item: &StartingItem,
) -> Result<(), InventoryError> {
    let change = InventoryChange::Add {
        item: item.id.clone(),
        count: u64::from(item.count),
        name: Some(item.name.clone()),
        look: Some(format!("{}, {KIT_WHY}.", item.name)),
        usage: Some(if item.kept {
            ItemUse::Kept
        } else {
            ItemUse::Consumed
        }),
        price_cp: item.price_cp,
        why: "starting equipment".to_owned(),
    };
    let reader = Arc::clone(app);
    let owner = owner.to_owned();
    run_blocking(
        move || change_own(&reader, &owner, change, (None, None)).map(|_| ()),
        InventoryError::Stopped,
    )
    .await
}

/// What hero `hero`'s ready pose shows it carrying, in words, from its finished build's starting
/// equipment ("wearing Chain Mail, wielding a Greatsword"); none for a hero no seat has built, or
/// whose kit holds no armour, shield or weapon. Read-only: for the look studio's ready pose.
pub async fn hero_gear(app: &AppState, hero: u64) -> Result<Option<String>, CreationRouteError> {
    let table = store::load(app).await?;
    Ok(table
        .as_ref()
        .and_then(|table| table.build_of(hero))
        .filter(|build| matches!(build.derivation, Some(Derivation::Complete { .. })))
        .and_then(|build| starting_kit(build.draft.picks()).ok())
        .and_then(|kit| kit.gear_words()))
}

/// Parses a canonical hero inventory owner id (`hero-<id>`) back into its numeric hero id.
fn parse_sheet_id(owner: &str) -> Option<u64> {
    let id = owner.strip_prefix("hero-")?.parse::<u64>().ok()?;
    (sheet_id(id) == owner).then_some(id)
}

/// Hydrates any hero inventories missing from `doc` using saved `kit_bag` entries in
/// `<players_dir>/hero-states.json` (`ALPHA-108`).
///
/// Only populates owners that are absent from `doc.inventories`, so an existing persisted
/// inventory (including any post-kit purchases, drops, or consumption) is never overwritten.
/// Returns the number of heroes hydrated.
pub(crate) fn hydrate_document_from_hero_states(app: &AppState, doc: &mut WorldDocument) -> usize {
    let heroes = match store::load_heroes_sync(app) {
        Ok(heroes) => heroes,
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_heal_failed source=hero_states error={}",
                error.key()
            ));
            return 0;
        }
    };
    let mut healed = 0;
    for (hero, state) in heroes {
        let owner = sheet_id(hero);
        if doc.inventories.contains_key(&owner) {
            continue;
        }
        let Some(items) = state.kit_bag.as_ref().filter(|items| !items.is_empty()) else {
            continue;
        };
        let inventory = match Inventory::new(&owner, OwnerKind::Character, items.clone()) {
            Ok(inventory) => inventory,
            Err(error) => {
                app.record_line(format!(
                    "CREATION kit_heal_failed hero={hero} source=hero_states error={}",
                    error.key()
                ));
                continue;
            }
        };
        let count = inventory.items.len();
        let delta = WorldDelta::inventories(vec![(owner, None)], vec![inventory]);
        match doc.apply(&delta) {
            Ok(()) => {
                app.record_line(format!(
                    "CREATION kit_healed hero={hero} items={count} source=hero_states"
                ));
                healed += 1;
            }
            Err(refusal) => {
                app.record_line(format!(
                    "CREATION kit_heal_failed hero={hero} source=hero_states refusal={refusal}"
                ));
            }
        }
    }
    healed
}

/// Lazily self-heals a missing hero inventory (`owner == "hero-<id>"`) in `app`'s [`WorldBook`]
/// from `hero-states.json`'s `kit_bag`, or from `creation.json`'s completed build starting kit
/// when `kit_bag` is absent (`ALPHA-108`).
///
/// Strictly idempotent: returns `false` without mutating when `owner` is already registered in
/// `WorldBook` or is not a hero id, and uses an `expect: None` inventory delta under `KIT_LOCK` so
/// concurrent readers can never duplicate items or coins. Returns `true` when the inventory is
/// present in `WorldBook` after this call healed (or raced with another healer on) it.
pub(crate) async fn hydrate_missing_hero_inventory(app: &Arc<AppState>, owner: &str) -> bool {
    let Some(hero) = parse_sheet_id(owner) else {
        return false;
    };
    if app.world_book().snapshot().inventories.contains_key(owner) {
        return false;
    }
    let _one_at_a_time = KIT_LOCK.lock().await;
    if app.world_book().snapshot().inventories.contains_key(owner) {
        return true;
    }
    let (table, heroes) = match store::load_both(app).await {
        Ok(loaded) => loaded,
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_heal_failed hero={hero} source=load error={}",
                error.key()
            ));
            return false;
        }
    };
    if let Some(items) = heroes
        .get(&hero)
        .and_then(|state| state.kit_bag.as_ref())
        .filter(|items| !items.is_empty())
    {
        match Inventory::new(owner, OwnerKind::Character, items.clone()) {
            Ok(inventory) => {
                let count = inventory.items.len();
                let book = app.world_book().clone();
                let owner_key = owner.to_owned();
                let commit = run_blocking(
                    move || {
                        book.commit(WorldDelta::inventories(
                            vec![(owner_key, None)],
                            vec![inventory],
                        ))
                    },
                    WorldCommitError::Unavailable,
                )
                .await;
                match commit {
                    Ok(()) => {
                        app.record_line(format!(
                            "CREATION kit_healed hero={hero} items={count} source=kit_bag"
                        ));
                        return true;
                    }
                    Err(WorldCommitError::Conflict { .. }) => {
                        return app.world_book().snapshot().inventories.contains_key(owner);
                    }
                    Err(error) => {
                        app.record_line(format!(
                            "CREATION kit_heal_failed hero={hero} source=kit_bag cause={}",
                            error.key()
                        ));
                        return false;
                    }
                }
            }
            Err(error) => {
                app.record_line(format!(
                    "CREATION kit_heal_failed hero={hero} source=kit_bag error={}",
                    error.key()
                ));
            }
        }
    }
    let has_complete_kit = table
        .as_ref()
        .and_then(|table| table.build_of(hero))
        .filter(|build| matches!(build.derivation, Some(Derivation::Complete { .. })))
        .is_some_and(|build| starting_kit(build.draft.picks()).is_ok());
    if !has_complete_kit {
        return false;
    }
    match hand_out_kit_locked(app, hero, true).await {
        Ok(KitOutcome::Given | KitOutcome::AlreadyGiven) => {
            app.record_line(format!(
                "CREATION kit_healed hero={hero} source=starting_kit"
            ));
            true
        }
        Ok(KitOutcome::Waits(reason)) => {
            app.record_line(format!(
                "CREATION kit_heal_failed hero={hero} source=starting_kit reason={reason}"
            ));
            false
        }
        Err(error) => {
            app.record_line(format!(
                "CREATION kit_heal_failed hero={hero} source=starting_kit error={}",
                error.key()
            ));
            false
        }
    }
}
