//! Host-backed inventory queries, ground state, judged-line execution, and seat bag mutations.

use std::collections::BTreeMap;

use df_rules::srd_equipment_prices::Weight;

use super::bag;
use super::judge::{
    GainContext, Judged, entries_token, is_uncatalogued_item, judge_deltas, materials_value_cp,
};
use super::operations;
use super::request::{self, InventoryError};
use super::routes::{record_changed, record_refused};
use super::store;
use super::types::{
    GainSource, Inventory, InventoryApplied, InventoryChange, InventoryDelta, InventoryItem,
    InventoryReason, ItemCount, logged_id,
};
use crate::engine::fence::FenceClaim;
use crate::state::AppState;
use crate::world::document::{OperationKey, WorldDocument};
use crate::world::store as world_store;

/// What `owner` holds now, for a line's or a picture's facts; nothing when they have no inventory
/// (most characters have none), or when it cannot be had (one `WORLD refused
/// verb=inventory_read error=<key>` line).
pub fn inventory_of(app: &AppState, owner: &str) -> Vec<InventoryItem> {
    match operations::get(&store::inventory_book(app), owner) {
        Ok(view) => view.inventory.items,
        Err(InventoryError::UnknownOwner { .. }) => Vec::new(),
        Err(error) => {
            record_refused(app, "read", &error);
            Vec::new()
        }
    }
}

/// What `inventory` becomes when its owner is paid `gp` gold pieces for `why` (a quest's
/// reward), planned and not made: the inventory after, what each change came to and the load.
/// Refused whole when it would load them past `capacity` or the gold is not a coin they hold.
pub(crate) fn plan_gold(
    inventory: &Inventory,
    gp: u64,
    why: &str,
    capacity: Weight,
) -> Result<(Inventory, Vec<InventoryApplied>, Weight), InventoryError> {
    bag::gaining_coins(
        inventory,
        (df_rules::coins::Denomination::Gp, gp),
        why,
        capacity,
    )
}

/// Held by a change that plans from the inventories and commits more than they, so no inventory
/// change plans from the snapshot it read (the quest's completion with its payouts).
pub(crate) fn writing() -> std::sync::MutexGuard<'static, ()> {
    store::writing()
}

/// The items `owner` holds in `world`, a snapshot the caller took: none when they have no
/// inventory. A page that shows several owners reads them all from one snapshot, so a purchase
/// that commits meanwhile cannot show the old bag beside the depleted shop.
pub(crate) fn inventory_in(world: &WorldDocument, owner: &str) -> Vec<InventoryItem> {
    world
        .inventories
        .get(owner)
        .map(|inventory| inventory.items.clone())
        .unwrap_or_default()
}

/// World-bible and active-place facts loaded once per judged-change call so `world/bible.json`
/// is never re-read repeatedly across judging, ground moves, and post-commit logging.
#[derive(Default)]
struct JudgedWorldContext {
    place_id: Option<String>,
    place_thing_ids: Vec<String>,
    bible_items: Vec<(String, u64)>,
    lying: Vec<ItemCount>,
    bible_error: Option<&'static str>,
}

impl JudgedWorldContext {
    fn load(app: &AppState, book: &crate::world::book::WorldBook) -> Self {
        let home = world_store::world_directory(app);
        let bible = match world_store::read_bible(&home) {
            Ok(bible) => bible,
            Err(error) => {
                return Self {
                    bible_error: Some(error.key()),
                    ..Self::default()
                };
            }
        };
        let place = world_store::read_active_place(&home, &bible)
            .ok()
            .flatten();
        let place_id = place.as_ref().map(|place| place.id.clone());
        let mut place_thing_ids: Vec<String> = Vec::new();
        if let Some(place) = &place {
            for stall in &place.stalls {
                for id in &stall.sells {
                    if let Some(item) = bible.item(id)
                        && !place_thing_ids.iter().any(|seen| seen == &item.id)
                    {
                        place_thing_ids.push(item.id.clone());
                    }
                }
            }
            for thing in &place.things {
                place_thing_ids.push(thing.id.clone());
            }
        }
        let lying: Vec<ItemCount> = place_id
            .as_deref()
            .and_then(|place| store::read_inventory(book, &ground_of(place)).ok())
            .map(|ground| {
                ground
                    .held()
                    .map(|item| ItemCount {
                        item: item.id.clone(),
                        count: item.count,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let bible_items = bible
            .items
            .into_iter()
            .map(|item| (item.id, item.base_value_cp))
            .collect();
        Self {
            place_id,
            place_thing_ids,
            bible_items,
            lying,
            bible_error: None,
        }
    }
}

/// [`judge_deltas`] of `deltas` against `inventory`, using preloaded `ctx` so `world/bible.json`
/// is read at most once.
fn judge_line(
    app: &AppState,
    inventory: &Inventory,
    deltas: &[InventoryDelta],
    present: &[String],
    ctx: &JudgedWorldContext,
) -> Judged {
    let finds = deltas
        .iter()
        .any(|delta| matches!(delta.source, Some(GainSource::Found | GainSource::Gathered)));
    if finds && let Some(error_key) = ctx.bible_error {
        app.record_line(format!("WORLD items_unavailable error={error_key}"));
    }
    let things: Vec<String> = if finds {
        ctx.place_thing_ids
            .iter()
            .cloned()
            .chain(ctx.lying.iter().map(|lies| lies.item.clone()))
            .collect()
    } else {
        Vec::new()
    };
    let needs_known = deltas.iter().any(|delta| {
        matches!(
            delta.source,
            Some(GainSource::Found | GainSource::Gathered | GainSource::Made)
        )
    });
    // A world with no bible knows no items of its own; the catalog still counts.
    let known: &[(String, u64)] = if needs_known { &ctx.bible_items } else { &[] };
    let searched = if finds {
        ctx.place_id
            .as_deref()
            .map_or_else(Vec::new, |place| app.deals().searched_at(place))
    } else {
        Vec::new()
    };
    let lying: &[ItemCount] = if finds { &ctx.lying } else { &[] };
    judge_deltas(
        inventory,
        deltas,
        &GainContext {
            things: &things,
            lying,
            searched: &searched,
            known,
            present,
        },
    )
}

/// The owner id of the ground of `place`: what is left there lies in it.
fn ground_of(place: &str) -> String {
    format!("ground-{place}")
}

/// What lies on the ground of the active place (left there by a line: thrown, dropped, set down),
/// by id and count; nothing when there is no active place or nothing lies there.
pub fn lying_here(app: &AppState) -> Vec<ItemCount> {
    lying_items_here(app)
        .into_iter()
        .map(|item| ItemCount {
            item: item.id,
            count: item.count,
        })
        .collect()
}

/// The items lying on the ground of the active place, with their words, for a judge's facts.
pub fn lying_items_here(app: &AppState) -> Vec<InventoryItem> {
    let Some(place) = active_place_id(app) else {
        return Vec::new();
    };
    store::read_inventory(&store::inventory_book(app), &ground_of(&place))
        .map(|ground| ground.held().cloned().collect())
        .unwrap_or_default()
}

/// The id of the active place, when there is one.
fn active_place_id(app: &AppState) -> Option<String> {
    let home = world_store::world_directory(app);
    let bible = world_store::read_bible(&home).ok()?;
    world_store::read_active_place(&home, &bible)
        .ok()
        .flatten()
        .map(|place| place.id)
}

/// Each found or gathered gain of `deltas`, a line of `owner` just taken: one `INVENTORY found
/// owner= item= from_thing=` line (`-` for what was gathered from the place itself), and a thing
/// found at marked searched at the active place, so it yields nothing more for the run.
fn record_found(app: &AppState, owner: &str, deltas: &[InventoryDelta], place: Option<&str>) {
    for delta in deltas.iter().filter(|delta| {
        matches!(delta.source, Some(GainSource::Found | GainSource::Gathered)) && delta.change > 0
    }) {
        let thing = delta.place_thing.as_deref().unwrap_or("-");
        app.record_line(format!(
            "INVENTORY found owner={} item={} from_thing={}",
            logged_id(owner),
            logged_id(&delta.item),
            logged_id(thing)
        ));
        // A thing searched to a find yields nothing more; what was picked back up off the
        // ground is no thing searched.
        let picked_up = delta.place_thing.as_deref() == Some(delta.item.as_str());
        if let (Some(place), Some(GainSource::Found), false) = (place, delta.source, picked_up) {
            app.deals().mark_searched(place, thing);
        }
    }
}

/// The `WORLD judged_entries` line of a judged line: the model's structured answer as ids and
/// numbers, what was refused and what code repaired.
fn record_entries(
    app: &AppState,
    owner: &str,
    deltas: &[InventoryDelta],
    (refused, repaired): (&[InventoryError], &[String]),
) {
    let keys = |keys: Vec<&str>| {
        if keys.is_empty() {
            "-".to_owned()
        } else {
            keys.join(",")
        }
    };
    app.record_line(format!(
        "WORLD judged_entries owner={owner} entries={} refused={} repaired={}",
        entries_token(deltas),
        keys(refused.iter().map(InventoryError::key).collect()),
        keys(repaired.iter().map(|item| logged_id(item)).collect())
    ));
}

/// Why a judged line was refused, for the judge to answer again: the typed `keys` of the
/// refusals, joined by `,`, and a `note` of ids and counts only (no model text).
pub struct InventoryMiss {
    pub keys: String,
    pub note: String,
}

/// What the judge is told of a refused answer: each refusal by its key and item (with the count
/// held and asked when the count was short), and for every item the gains name as paid or used,
/// the count they name together against the count that goes down in the line.
fn refusal_note(deltas: &[InventoryDelta], refused: &[InventoryError]) -> String {
    let refusals: Vec<String> = refused
        .iter()
        .map(|error| match error {
            InventoryError::Insufficient {
                item, have, asked, ..
            } => format!(
                "insufficient {} (holds {have}, asked {asked})",
                logged_id(item)
            ),
            InventoryError::UnsourcedGain { item } | InventoryError::UnreasonedLoss { item } => {
                format!("{} {}", error.key(), logged_id(item))
            }
            other => other.key().to_owned(),
        })
        .collect();
    let mut named: BTreeMap<&str, u64> = BTreeMap::new();
    for gain in deltas.iter().filter(|delta| {
        delta.change > 0 && matches!(delta.source, Some(GainSource::Exchange | GainSource::Made))
    }) {
        for paid in gain.paid_with.iter().chain(&gain.made_from) {
            let total = named.entry(paid.item.as_str()).or_default();
            *total = u64::saturating_add(*total, paid.count);
        }
    }
    let payments: Vec<String> = named
        .into_iter()
        .map(|(item, claimed)| {
            let gone: u64 = deltas
                .iter()
                .filter(|delta| delta.change < 0 && delta.item == item)
                .map(|delta| delta.change.unsigned_abs())
                .sum();
            format!("{} named {claimed}, goes down {gone}", logged_id(item))
        })
        .collect();
    let mut note = format!(
        "inventory_changes was refused and nothing of it was applied: {}.",
        refusals.join("; ")
    );
    if !payments.is_empty() {
        note.push_str(&format!(
            " Payments the gains name against what goes down in the line: {}.",
            payments.join("; ")
        ));
    }
    note
}

/// Judges `deltas` as [`take_judged_changes`] would, without changing anything: `None` when every
/// entry stands (or the character has no inventory), else why it was refused, for the judge to
/// answer again. A refused answer is one `WORLD judged_entries` line.
pub fn judged_miss(
    app: &AppState,
    owner: &str,
    deltas: &[InventoryDelta],
    present: &[String],
) -> Option<InventoryMiss> {
    if deltas.iter().all(|delta| delta.change == 0) {
        return None;
    }
    let book = store::inventory_book(app);
    let inventory = store::read_inventory(&book, owner).ok()?;
    let needs_world = deltas.iter().any(|delta| {
        matches!(
            delta.source,
            Some(GainSource::Found | GainSource::Gathered | GainSource::Made)
        )
    });
    let ctx = if needs_world {
        JudgedWorldContext::load(app, &book)
    } else {
        JudgedWorldContext::default()
    };
    let Judged {
        refused, repaired, ..
    } = judge_line(app, &inventory, deltas, present, &ctx);
    if refused.is_empty() {
        return None;
    }
    record_entries(app, owner, deltas, (&refused, &repaired));
    Some(InventoryMiss {
        keys: refused
            .iter()
            .map(InventoryError::key)
            .collect::<Vec<_>>()
            .join(","),
        note: refusal_note(deltas, &refused),
    })
}

/// Takes `deltas`, a model's word on what a line of `owner` moved, into their inventory, and
/// answers each change as taken. Each delta is judged on its own, in order, and each gain against
/// its source ([`judge_deltas`]; `present` are the ids of the characters there): one code refuses
/// (an item named twice, a reason that does not fit, a kept item used up, a count below zero, a new
/// item without its words, a gain with no valid source) is one `WORLD refused
/// verb=inventory_judged error=<key>` line and refuses the whole line: nothing of it is taken.
/// Otherwise the changes are one atomic batch, and each change taken is one `WORLD
/// inventory_changed` line. A character
/// with no inventory has nothing to change.
pub fn take_judged_changes(
    app: &AppState,
    owner: &str,
    deltas: &[InventoryDelta],
    present: &[String],
) -> Vec<InventoryApplied> {
    if deltas.iter().all(|delta| delta.change == 0) {
        return Vec::new();
    }
    let book = store::inventory_book(app);
    let inventory = match store::read_inventory(&book, owner) {
        Ok(inventory) => inventory,
        Err(InventoryError::UnknownOwner { .. }) => return Vec::new(),
        Err(error) => {
            record_refused(app, "judged", &error);
            return Vec::new();
        }
    };
    let ctx = JudgedWorldContext::load(app, &book);
    let Judged {
        changes,
        refused,
        repaired,
    } = judge_line(app, &inventory, deltas, present, &ctx);
    for error in &refused {
        record_refused(app, "judged", error);
    }
    if !refused.is_empty() || !repaired.is_empty() {
        record_entries(app, owner, deltas, (&refused, &repaired));
    }
    if changes.is_empty() {
        return Vec::new();
    }
    // A hero carries what a line gives them only within their capacity (as weighed for the line,
    // `OpenDeals::weigh`, or computed on demand after restart), as a purchase or a deal:
    // `over_capacity` takes none of it.
    let capacity = app.deals().capacity_or_compute(app, owner);
    // What the line leaves at the place, and what it picks back up from its ground, move between
    // the bag and the ground in the same transaction.
    let left: Vec<ItemCount> = deltas
        .iter()
        .filter(|delta| delta.reason == Some(InventoryReason::Left) && delta.change < 0)
        .map(|delta| ItemCount {
            item: delta.item.clone(),
            count: delta.change.unsigned_abs(),
        })
        .collect();
    let picked: Vec<ItemCount> = deltas
        .iter()
        .filter(|delta| {
            delta.source == Some(GainSource::Found)
                && delta.place_thing.as_deref() == Some(delta.item.as_str())
                && ctx.lying.iter().any(|lies| lies.item == delta.item)
        })
        .map(|delta| ItemCount {
            item: delta.item.clone(),
            count: delta.change.unsigned_abs(),
        })
        .collect();
    let ground = ctx.place_id.as_deref().map(ground_of);
    let moves = ground
        .as_deref()
        .filter(|_| !left.is_empty() || !picked.is_empty())
        .map(|ground| operations::GroundMove {
            owner: ground,
            left: &left,
            picked: &picked,
        });
    let gather_ctx = GainContext {
        things: &[],
        lying: &[],
        searched: &[],
        known: &ctx.bible_items,
        present,
    };
    let non_sellable: Vec<String> = deltas
        .iter()
        .filter(|delta| {
            if delta.change <= 0 || !is_uncatalogued_item(&delta.item, &gather_ctx) {
                return false;
            }
            match delta.source {
                Some(GainSource::Gathered) => true,
                Some(GainSource::Made) => {
                    let input_cp = materials_value_cp(&inventory, &gather_ctx, &delta.made_from);
                    let uses_non_sellable = delta
                        .made_from
                        .iter()
                        .any(|material| inventory.non_sellable.contains(&material.item));
                    input_cp == 0 || uses_non_sellable
                }
                _ => false,
            }
        })
        .map(|delta| delta.item.clone())
        .collect();
    match operations::change_tagged(&book, owner, &changes, capacity, moves, &non_sellable) {
        Ok(changed) => {
            record_changed(app, &changed);
            record_left(app, owner, &left, ctx.place_id.as_deref());
            record_found(app, owner, deltas, ctx.place_id.as_deref());
            changed.applied
        }
        Err(error) => {
            record_refused(app, "judged", &error);
            Vec::new()
        }
    }
}

/// Shared commit path for seat-bag changes (`change_own_with_capacity` and `drop_own`): handles
/// idempotent replay without duplicate logging, records fresh changes, or logs a `bag` refusal.
fn commit_bag_change(
    app: &AppState,
    owner: &str,
    change: InventoryChange,
    capacity: Option<Weight>,
    moves: Option<operations::GroundMove<'_>>,
    (claim, operation): (Option<FenceClaim>, Option<OperationKey>),
    on_fresh: impl FnOnce(),
) -> Result<Vec<InventoryApplied>, InventoryError> {
    let book = store::inventory_book_claimed(app, claim);
    match operations::change_keyed(&book, operation.as_ref(), owner, &[change], capacity, moves) {
        // A repeat of a change already applied answers what it changed and records nothing.
        Ok(once) if once.replayed => Ok(once.value.applied),
        Ok(once) => {
            let changed = once.value;
            record_changed(app, &changed);
            on_fresh();
            Ok(changed.applied)
        }
        Err(error) => {
            record_refused(app, "bag", &error);
            Err(error)
        }
    }
}

/// One change `owner`'s own hands make (a seat's Bag: using or dropping a thing), taken or refused
/// whole: each change one `WORLD inventory_changed` line, a refusal one `WORLD refused
/// verb=inventory_bag` line. `claim` is the seat's fence claim, checked again where the change is
/// committed (none for a change no seat made). Enforces `check_load` (`STR * 15 lb`, SRD p. 178)
/// for additions when the hero's carrying capacity is known, except for starting-equipment
/// hand-outs (SRD p. 15).
pub(crate) fn change_own(
    app: &AppState,
    owner: &str,
    change: InventoryChange,
    (claim, operation): (Option<FenceClaim>, Option<OperationKey>),
) -> Result<Vec<InventoryApplied>, InventoryError> {
    let capacity =
        if matches!(change, InventoryChange::Add { .. }) && change.why() != "starting equipment" {
            app.deals().capacity_or_compute(app, owner)
        } else {
            None
        };
    change_own_with_capacity(app, owner, change, capacity, (claim, operation))
}

/// [`change_own`] with an explicit carrying capacity override for `check_load`.
pub(crate) fn change_own_with_capacity(
    app: &AppState,
    owner: &str,
    change: InventoryChange,
    capacity: Option<Weight>,
    key: (Option<FenceClaim>, Option<OperationKey>),
) -> Result<Vec<InventoryApplied>, InventoryError> {
    commit_bag_change(app, owner, change, capacity, None, key, || {})
}

/// What the world answered the change named `key` when it applied it: the changes it made, none
/// when it has not applied it. A repeat is answered from this, whatever the bag holds now.
pub(crate) fn recorded_change(
    app: &AppState,
    key: &OperationKey,
) -> Result<Option<Vec<InventoryApplied>>, InventoryError> {
    Ok(store::recorded::<request::Changed>(app.world_book(), key)?.map(|changed| changed.applied))
}

/// `count` of `item` that `owner`'s own hands put down (a seat's Bag: dropping it), onto the ground
/// of the place they are at, as a line that leaves it there does: it lies there to be picked back
/// up. With no active place it is only gone from the bag. Taken or refused whole, as
/// [`change_own`]; each thing left is one `INVENTORY left` line.
pub(crate) fn drop_own(
    app: &AppState,
    owner: &str,
    item: &str,
    count: u64,
    key: (Option<FenceClaim>, Option<OperationKey>),
) -> Result<Vec<InventoryApplied>, InventoryError> {
    let change = InventoryChange::Remove {
        item: item.to_owned(),
        count,
        why: "dropped".to_owned(),
    };
    let left = [ItemCount {
        item: item.to_owned(),
        count,
    }];
    let place = active_place_id(app);
    let ground = place.as_deref().map(ground_of);
    let moves = ground.as_deref().map(|ground| operations::GroundMove {
        owner: ground,
        left: &left,
        picked: &[],
    });
    commit_bag_change(app, owner, change, None, moves, key, || {
        if place.is_some() {
            record_left(app, owner, &left, place.as_deref());
        }
    })
}

/// One `INVENTORY left owner= item= qty= at=` line for each thing `owner` left at `place`.
fn record_left(app: &AppState, owner: &str, left: &[ItemCount], place: Option<&str>) {
    for left in left {
        app.record_line(format!(
            "INVENTORY left owner={} item={} qty={} at={}",
            logged_id(owner),
            logged_id(&left.item),
            left.count,
            place.map_or("-", logged_id)
        ));
    }
}
