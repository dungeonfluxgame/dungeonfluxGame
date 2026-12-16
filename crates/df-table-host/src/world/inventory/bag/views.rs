//! Read-only bag and shop projections for phone UI and diagnostics.

use serde::Serialize;

use df_rules::coins::{Denomination, Price};
use df_rules::srd_equipment_prices::{EquipmentItem, Weight, equipment};

use super::coins::{coins_cp, counting_coin};
use super::weight::{
    capacity_of, carried, holder, load_of, shares, unit_weight, weight_limit, weight_of,
};
use crate::state::AppState;
use crate::world::document::WorldDocument;
use crate::world::inventory::{Inventory, InventoryError, OwnerKind, check_owner};

/// One line of a bag: `count` of `item`, carried (`container` none) or in a container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BagLine {
    pub item: String,
    pub name: String,
    pub count: u64,
    /// One unit's weight, and these units'; none for an item the catalog does not weigh.
    pub unit_weight: Option<Weight>,
    pub weight: Option<Weight>,
    pub container: Option<String>,
}

/// How full a container is that takes only some things, in shares: a quiver holds 20 shares, an
/// arrow is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ShareLoad {
    pub used: u64,
    pub most: u64,
}

/// One container of a bag: what its contents weigh against what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContainerLoad {
    pub container: String,
    pub name: String,
    /// How many of this container the owner has; the capacity is all of them together.
    pub count: u64,
    pub load: Weight,
    /// The weight it holds (backpack, pouch, sack, basket).
    pub weight_capacity: Option<Weight>,
    /// For one that takes only some things (quiver, crossbow bolt case, map or scroll case).
    pub shares: Option<ShareLoad>,
}

/// A coin item of a bag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoinLine {
    pub item: String,
    pub name: String,
    pub coin: Denomination,
    pub count: u64,
}

/// What a hero carries: each item by where it is, each container's load, the coins, and the total
/// weight against the carrying capacity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BagView {
    pub owner: String,
    pub lines: Vec<BagLine>,
    pub containers: Vec<ContainerLoad>,
    pub coins: Vec<CoinLine>,
    pub coins_cp: u64,
    /// Everything carried, coins included (50 coins weigh a pound, SRD p.89).
    pub weight: Weight,
    /// The ids of held items the catalog gives no weight, left out of `weight`.
    pub unweighed: Vec<String>,
    /// Strength × 15 lb (SRD p.178); none when the hero has no sheet or no admitted size.
    pub capacity: Option<Weight>,
}

/// The bag of `inventory` with the carrying capacity `capacity`.
pub(in crate::world::inventory) fn view_of_bag(
    inventory: &Inventory,
    capacity: Option<Weight>,
) -> Result<BagView, InventoryError> {
    let mut lines = Vec::new();
    let mut coins = Vec::new();
    for item in inventory.held() {
        if let Some(coin) = item.coin {
            coins.push(CoinLine {
                item: item.id.clone(),
                name: item.name.clone(),
                coin,
                count: item.count,
            });
            continue;
        }
        let line = |count: u64, container: Option<String>| {
            Ok::<_, InventoryError>(BagLine {
                item: item.id.clone(),
                name: item.name.clone(),
                count,
                unit_weight: unit_weight(item),
                weight: weight_of(inventory, item, count)?,
                container,
            })
        };
        let mut loose = item.count;
        for stowed in inventory
            .stowed
            .iter()
            .filter(|stowed| stowed.item == item.id)
        {
            loose -= stowed.count.min(loose);
            lines.push(line(stowed.count, Some(stowed.container.clone()))?);
        }
        if loose > 0 {
            lines.push(line(loose, None)?);
        }
    }
    let mut containers = Vec::new();
    for item in inventory.held() {
        let Some(capacity) = holder(&item.id) else {
            continue;
        };
        let shares = if capacity.only.is_empty() {
            None
        } else {
            let (used, most) = shares(inventory, &item.id, capacity.only)?;
            Some(ShareLoad { used, most })
        };
        containers.push(ContainerLoad {
            container: item.id.clone(),
            name: item.name.clone(),
            count: item.count,
            load: load_of(inventory, &item.id)?,
            weight_capacity: weight_limit(inventory, &item.id)?,
            shares,
        });
    }
    let (weight, unweighed) = carried(inventory)?;
    Ok(BagView {
        owner: inventory.owner.clone(),
        lines,
        containers,
        coins,
        coins_cp: coins_cp(inventory)?,
        weight,
        unweighed,
        capacity,
    })
}

/// What hero `hero` carries ([`BagView`]); `unknown_owner` when they have no inventory. A hero
/// with no sheet or admitted size has no capacity in the view. Read-only.
pub(crate) async fn bag_view(app: &AppState, hero: &str) -> Result<BagView, InventoryError> {
    bag_view_in(app, &app.world_book().snapshot(), hero).await
}

/// [`bag_view`] of the hero's inventory in `world`, a snapshot the caller took (a page that shows
/// the bag and the shops reads both from one).
pub(crate) async fn bag_view_in(
    app: &AppState,
    world: &WorldDocument,
    hero: &str,
) -> Result<BagView, InventoryError> {
    let capacity = match capacity_of(app, hero).await {
        Ok(capacity) => Some(capacity),
        Err(InventoryError::NoCarryingCapacity { .. }) => None,
        Err(error) => return Err(error),
    };
    check_owner(hero)?;
    let inventory = world
        .inventories
        .get(hero)
        .ok_or_else(|| InventoryError::UnknownOwner {
            owner: hero.to_owned(),
        })?;
    view_of_bag(inventory, capacity)
}

/// One ware of a shop: how many it has, its price for `per` units and one unit's weight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StockLine {
    pub item: String,
    pub name: String,
    pub in_stock: u64,
    /// What `per` units cost: the catalog's for a catalog item, the shop's own for another.
    pub price: Price,
    pub per: u32,
    pub unit_weight: Option<Weight>,
    /// Bought by a tap (`buy`): a catalog item. Another ware is bought by talking.
    pub buyable: bool,
}

/// A shop's stock, for the phone's Shop page. The shop's id is its keeper's character id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShopView {
    pub keeper: String,
    /// The coin the shop counts in: the most valuable coin it holds.
    pub coin: Option<Denomination>,
    pub lines: Vec<StockLine>,
}

/// The stock of `inventory`, a shop.
pub(in crate::world::inventory) fn view_of_shop(
    inventory: &Inventory,
) -> Result<ShopView, InventoryError> {
    if inventory.kind != OwnerKind::Shop {
        return Err(InventoryError::NotAShop {
            owner: inventory.owner.clone(),
        });
    }
    let lines = inventory
        .held()
        .filter(|item| item.coin.is_none())
        .filter_map(|item| {
            let catalog = equipment(&item.id);
            let line = match catalog.and_then(|entry| Some((entry, entry.cost?))) {
                Some((entry, cost)) => StockLine {
                    item: item.id.clone(),
                    name: item.name.clone(),
                    in_stock: item.count,
                    price: cost,
                    per: entry.per,
                    unit_weight: Some(entry.unit_weight()),
                    buyable: true,
                },
                None => StockLine {
                    item: item.id.clone(),
                    name: item.name.clone(),
                    in_stock: item.count,
                    price: Price::from_copper(item.price_cp?),
                    per: 1,
                    unit_weight: catalog.map(EquipmentItem::unit_weight),
                    buyable: false,
                },
            };
            Some(line)
        })
        .collect();
    Ok(ShopView {
        keeper: inventory.owner.clone(),
        coin: counting_coin(&inventory.items),
        lines,
    })
}

/// The stock of shop `shop` ([`ShopView`]); `unknown_owner` or `not_a_shop` otherwise. Read-only.
pub(crate) async fn shop_view(app: &AppState, shop: &str) -> Result<ShopView, InventoryError> {
    shop_view_in(&app.world_book().snapshot(), shop)
}

/// [`shop_view`] of the shop's inventory in `world`, a snapshot the caller took.
pub(crate) fn shop_view_in(world: &WorldDocument, shop: &str) -> Result<ShopView, InventoryError> {
    check_owner(shop)?;
    let inventory = world
        .inventories
        .get(shop)
        .ok_or_else(|| InventoryError::UnknownOwner {
            owner: shop.to_owned(),
        })?;
    view_of_shop(inventory)
}
