//! Weight, container capacities, stowing, and carrying capacity calculations.

use df_rules::srd_equipment_prices::{
    COIN_WEIGHT, Capacity, EquipmentItem, Weight, carrying_capacity, equipment,
};

use crate::state::AppState;
use crate::world::inventory::{Inventory, InventoryError, InventoryItem, Stowed};

/// The weight of one unit of `item`: a coin's, or its catalog unit weight; none when the catalog
/// does not list it.
pub(super) fn unit_weight(item: &InventoryItem) -> Option<Weight> {
    if item.coin.is_some() {
        return Some(COIN_WEIGHT);
    }
    equipment(&item.id).map(EquipmentItem::unit_weight)
}

/// The capacity of `id` as a holder of items: a catalog container with a weight limit or a list
/// of the things it takes.
pub(super) fn holder(id: &str) -> Option<Capacity> {
    equipment(id)
        .and_then(|entry| entry.capacity)
        .filter(|capacity| capacity.weight.is_some() || !capacity.only.is_empty())
}

/// Whether `id` is a container of the catalog.
fn is_container(id: &str) -> bool {
    equipment(id).is_some_and(|entry| entry.capacity.is_some())
}

/// The catalog id of `id` (an inventory id may be a kit's name for it).
fn catalog_id(id: &str) -> Option<&'static str> {
    equipment(id).map(|entry| entry.id)
}

/// How many of `container` the owner holds.
fn held(inventory: &Inventory, id: &str) -> u64 {
    inventory.item(id).map_or(0, |item| item.count)
}

fn stowed_in<'a>(inventory: &'a Inventory, container: &'a str) -> impl Iterator<Item = &'a Stowed> {
    inventory
        .stowed
        .iter()
        .filter(move |stowed| stowed.container == container)
}

/// The typed refusal of a weight, share or count of `owner`'s `item` that would not fit in u64.
pub(super) fn overflow(owner: &str, item: &str) -> InventoryError {
    InventoryError::Overflow {
        owner: owner.to_owned(),
        item: item.to_owned(),
    }
}

/// The weight of `count` of `item`, or none when its weight is not known; `overflow` when it does
/// not fit.
pub(super) fn weight_of(
    inventory: &Inventory,
    item: &InventoryItem,
    count: u64,
) -> Result<Option<Weight>, InventoryError> {
    unit_weight(item)
        .map(|each| {
            each.checked_times(count)
                .ok_or_else(|| overflow(&inventory.owner, &item.id))
        })
        .transpose()
}

/// What the things stowed in `container` weigh.
pub(super) fn load_of(inventory: &Inventory, container: &str) -> Result<Weight, InventoryError> {
    stowed_in(inventory, container).try_fold(Weight::ZERO, |load, stowed| {
        let weight = match inventory.item(&stowed.item) {
            Some(item) => weight_of(inventory, item, stowed.count)?.unwrap_or(Weight::ZERO),
            None => Weight::ZERO,
        };
        load.checked_add(weight)
            .ok_or_else(|| overflow(&inventory.owner, container))
    })
}

/// A container that takes only some things, as shares: each listed thing is `whole / most`
/// shares, and one container holds `whole` (a Map or Scroll Case: 10 shares, a sheet of paper 1, a
/// sheet of parchment 2).
fn whole_shares(only: &[(&str, u32)]) -> u64 {
    only.iter()
        .fold(1, |whole, (_, most)| lcm(whole, u64::from(*most)))
}

fn lcm(a: u64, b: u64) -> u64 {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a / x.max(1) * b
}

/// The shares of `item` in a container taking only `only`, or none when it is not listed.
fn share_of(only: &[(&str, u32)], item: &str) -> Option<u64> {
    let id = catalog_id(item)?;
    let most = only.iter().find(|(listed, _)| *listed == id)?.1;
    Some(whole_shares(only) / u64::from(most))
}

/// The shares used of `container` (one taking only some things) and the shares it holds.
pub(super) fn shares(
    inventory: &Inventory,
    container: &str,
    only: &[(&str, u32)],
) -> Result<(u64, u64), InventoryError> {
    let too_many = || overflow(&inventory.owner, container);
    let used = stowed_in(inventory, container).try_fold(0_u64, |used, stowed| {
        let each = share_of(only, &stowed.item).unwrap_or(0);
        each.checked_mul(stowed.count)
            .and_then(|these| used.checked_add(these))
            .ok_or_else(too_many)
    })?;
    let most = whole_shares(only)
        .checked_mul(held(inventory, container))
        .ok_or_else(too_many)?;
    Ok((used, most))
}

/// What `container` holds by weight, all of them together; none when it has no weight limit.
pub(super) fn weight_limit(
    inventory: &Inventory,
    container: &str,
) -> Result<Option<Weight>, InventoryError> {
    holder(container)
        .and_then(|capacity| capacity.weight)
        .map(|limit| {
            limit
                .checked_times(held(inventory, container))
                .ok_or_else(|| overflow(&inventory.owner, container))
        })
        .transpose()
}

/// How many more of `item` fit in `container`: none when the owner holds no such container, it
/// does not take the item, or the item's weight is not known.
pub(super) fn room(
    inventory: &Inventory,
    container: &str,
    item: &str,
) -> Result<u64, InventoryError> {
    let Some(capacity) = holder(container).filter(|_| held(inventory, container) > 0) else {
        return Ok(0);
    };
    if is_container(item) {
        return Ok(0);
    }
    if !capacity.only.is_empty() {
        let Some(each) = share_of(capacity.only, item) else {
            return Ok(0);
        };
        let (used, most) = shares(inventory, container, capacity.only)?;
        return Ok(most.saturating_sub(used) / each);
    }
    let Some(limit) = weight_limit(inventory, container)? else {
        return Ok(0);
    };
    let Some(each) = inventory.item(item).and_then(unit_weight) else {
        return Ok(0);
    };
    // A load over the limit (a container that lost a twin) has no room, not a negative one.
    let free = limit
        .milli_pounds()
        .saturating_sub(load_of(inventory, container)?.milli_pounds());
    Ok(free.checked_div(each.milli_pounds()).unwrap_or(u64::MAX))
}

/// Whether `container` could take one `item` when it is empty.
pub(super) fn could_hold(
    inventory: &Inventory,
    container: &str,
    item: &str,
) -> Result<bool, InventoryError> {
    let Some(capacity) = holder(container) else {
        return Ok(false);
    };
    if !capacity.only.is_empty() {
        return Ok(share_of(capacity.only, item).is_some());
    }
    let limit = weight_limit(inventory, container)?;
    let each = inventory.item(item).and_then(unit_weight);
    Ok(!is_container(item) && matches!((limit, each), (Some(limit), Some(each)) if each <= limit))
}

/// Whether what is stowed in `container` is within its capacity.
fn fits(inventory: &Inventory, container: &str) -> Result<bool, InventoryError> {
    let Some(capacity) = holder(container) else {
        return Ok(false);
    };
    if !capacity.only.is_empty() {
        let (used, most) = shares(inventory, container, capacity.only)?;
        return Ok(used <= most);
    }
    let limit = weight_limit(inventory, container)?;
    let load = load_of(inventory, container)?;
    Ok(limit.is_some_and(|limit| load <= limit))
}

/// Keeps what `inventory` has stowed true after a change: an entry whose container is gone, or
/// that holds none, goes; an item whose count fell keeps in its containers no more than it has
/// (the newest entries give up first, as what is carried loose is used first); a container whose
/// count fell keeps what still fits, the rest coming out to be carried.
pub(in crate::world::inventory) fn settle_stowed(
    inventory: &mut Inventory,
) -> Result<(), InventoryError> {
    let counts: Vec<(String, u64)> = inventory
        .items
        .iter()
        .map(|item| (item.id.clone(), item.count))
        .collect();
    let count_of = |id: &str| {
        counts
            .iter()
            .find(|(held, _)| held == id)
            .map_or(0, |(_, count)| *count)
    };
    inventory
        .stowed
        .retain(|stowed| stowed.count > 0 && count_of(&stowed.container) > 0);
    for (item, count) in &counts {
        let mut left = *count;
        for stowed in inventory
            .stowed
            .iter_mut()
            .filter(|stowed| stowed.item == *item)
        {
            stowed.count = stowed.count.min(left);
            left -= stowed.count;
        }
    }
    inventory.stowed.retain(|stowed| stowed.count > 0);
    let containers: Vec<String> = inventory
        .stowed
        .iter()
        .map(|stowed| stowed.container.clone())
        .collect();
    for container in containers {
        while !fits(inventory, &container)? {
            let Some(last) = inventory
                .stowed
                .iter()
                .rposition(|stowed| stowed.container == container)
            else {
                break;
            };
            inventory.stowed.remove(last);
        }
    }
    Ok(())
}

/// Puts `count` of `item` into `container`, beside any of it already there.
pub(super) fn stow(
    inventory: &mut Inventory,
    item: &str,
    container: &str,
    count: u64,
) -> Result<(), InventoryError> {
    if count == 0 {
        return Ok(());
    }
    let owner = inventory.owner.clone();
    match inventory
        .stowed
        .iter_mut()
        .find(|stowed| stowed.item == item && stowed.container == container)
    {
        Some(stowed) => {
            stowed.count = stowed
                .count
                .checked_add(count)
                .ok_or_else(|| overflow(&owner, item))?;
        }
        None => inventory.stowed.push(Stowed {
            item: item.to_owned(),
            container: container.to_owned(),
            count,
        }),
    }
    Ok(())
}

/// What everything `inventory` holds weighs, and the ids of what has no known weight.
pub(super) fn carried(inventory: &Inventory) -> Result<(Weight, Vec<String>), InventoryError> {
    let mut unweighed = Vec::new();
    let mut total = Weight::ZERO;
    for item in inventory.held() {
        match weight_of(inventory, item, item.count)? {
            Some(weight) => {
                total = total
                    .checked_add(weight)
                    .ok_or_else(|| overflow(&inventory.owner, &item.id))?;
            }
            None => unweighed.push(item.id.clone()),
        }
    }
    Ok((total, unweighed))
}

/// What `inventory` carries, in pounds for a log line (`overflow` past u64).
pub(in crate::world::inventory) fn carried_pounds(
    inventory: &Inventory,
) -> Result<String, InventoryError> {
    carried(inventory).map(|(weight, _)| pounds(weight))
}

/// What `after` carries, refused (`over_capacity`) when it passes `capacity` and is more than
/// `before` carried: a load already over is not made worse.
pub(in crate::world::inventory) fn check_load(
    before: &Inventory,
    after: &Inventory,
    capacity: Weight,
) -> Result<Weight, InventoryError> {
    let (was, _) = carried(before)?;
    let (weight, _) = carried(after)?;
    if weight > capacity && weight > was {
        return Err(InventoryError::OverCapacity {
            owner: before.owner.clone(),
            milli_pounds: weight.milli_pounds(),
            capacity_milli_pounds: capacity.milli_pounds(),
        });
    }
    Ok(weight)
}

/// The carrying capacity of hero `owner` from their sheet (Strength and size, SRD p.178), or
/// `no_carrying_capacity` when they have no sheet or no admitted size.
pub(crate) async fn capacity_of(app: &AppState, owner: &str) -> Result<Weight, InventoryError> {
    let none = || InventoryError::NoCarryingCapacity {
        owner: owner.to_owned(),
    };
    let summary = crate::creation::hero_summary(app, owner)
        .await
        .map_err(|_| none())?
        .ok_or_else(none)?;
    let size = summary.size.ok_or_else(none)?;
    Ok(carrying_capacity(summary.strength, size))
}

/// A weight for a log line: pounds with their fraction, no unit.
pub(super) fn pounds(weight: Weight) -> String {
    weight.to_string().trim_end_matches(" lb").to_owned()
}
