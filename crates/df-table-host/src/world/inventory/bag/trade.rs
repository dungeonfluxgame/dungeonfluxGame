//! Purchases, coin payments, starting kits, and pack unpacking.

use serde::Serialize;

use df_rules::coins::{Denomination, Price};
use df_rules::srd_equipment_prices::{EquipmentItem, Weight, equipment, item_id};

use super::coins::{coin_terms, coins_cp, gaining_coins};
use super::weight::{capacity_of, check_load, could_hold, holder, overflow, pounds, room, stow};
use crate::blocking::run_blocking;
use crate::engine::fence::FenceClaim;
use crate::state::AppState;
use crate::world::document::OperationKey;
use crate::world::inventory::routes::record_changed;
use crate::world::inventory::{
    Inventory, InventoryApplied, InventoryChange, InventoryError, ItemCount, ItemUse, OwnerKind,
    apply_changes, exchange, logged_id, operations, request, store,
};

/// What one purchase came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Bought {
    pub owner: String,
    pub shop: String,
    pub item: String,
    pub qty: u64,
    pub price: Price,
    /// The buyer's coins before and after, in copper.
    pub coins_before_cp: u64,
    pub coins_after_cp: u64,
    /// What the buyer carries after the purchase, and their carrying capacity.
    pub weight: Weight,
    pub capacity: Weight,
}

/// The goods of a purchase stowed in `buyer`: a pack's contents in place of the pack (the pack's
/// own line taken out), stowed in its own container as far as they fit; other goods in the
/// buyer's containers as far as they fit, the rest carried.
fn arrange(
    buyer: Inventory,
    entry: &EquipmentItem,
    (item, qty): (&str, u64),
) -> Result<(Inventory, Vec<InventoryApplied>), InventoryError> {
    if entry.contents.is_empty() {
        return stow_goods(buyer, item, qty).map(|buyer| (buyer, Vec::new()));
    }
    let why = format!("unpacked from {}", entry.name);
    let mut changes = vec![InventoryChange::Remove {
        item: item.to_owned(),
        count: qty,
        why: why.clone(),
    }];
    for (id, count) in entry.contents {
        let content = equipment(id).ok_or_else(|| InventoryError::UnknownItem {
            owner: buyer.owner.clone(),
            item: (*id).to_owned(),
        })?;
        changes.push(InventoryChange::Add {
            item: (*id).to_owned(),
            count: u64::from(*count)
                .checked_mul(qty)
                .ok_or_else(|| overflow(&buyer.owner, id))?,
            name: Some(content.name.to_owned()),
            look: Some(format!("{}, from a {}.", content.name, entry.name)),
            usage: Some(if content.used_up {
                ItemUse::Consumed
            } else {
                ItemUse::Kept
            }),
            price_cp: content.price_for(1).map(Price::copper),
            why: why.clone(),
        });
    }
    let (mut buyer, applied) = apply_changes(&buyer, &changes)?;
    // The pack is gone once unpacked: no line of none of it is kept (a bag never shows "x0" of a
    // pack it opened).
    buyer.items.retain(|held| held.id != item || held.count > 0);
    let containers: Vec<&str> = entry
        .contents
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| holder(id).is_some())
        .collect();
    for (id, count) in entry.contents {
        // The counts were checked when they were added.
        let mut left = u64::from(*count) * qty;
        for container in &containers {
            let fitting = room(&buyer, container, id)?.min(left);
            stow(&mut buyer, id, container, fitting)?;
            left -= fitting;
        }
    }
    Ok((buyer, applied))
}

/// `qty` of `item`, just added to `buyer`, put into the buyer's containers that could hold it as
/// far as they have room, in order: those that take only some things first (a quiver for arrows),
/// then the others as held. What does not fit is carried as it is; only the carrying capacity
/// limits what a hero takes.
fn stow_goods(mut buyer: Inventory, item: &str, qty: u64) -> Result<Inventory, InventoryError> {
    let mut candidates: Vec<String> = Vec::new();
    for held in buyer.held() {
        if held.id != item && could_hold(&buyer, &held.id, item)? {
            candidates.push(held.id.clone());
        }
    }
    candidates.sort_by_key(|id| holder(id).is_some_and(|capacity| capacity.only.is_empty()));
    let mut left = qty;
    for container in &candidates {
        let fitting = room(&buyer, container, item)?.min(left);
        stow(&mut buyer, item, container, fitting)?;
        left -= fitting;
    }
    Ok(buyer)
}

/// The goods and coins a purchase of `qty` of `item` from `shop` by `buyer` moves.
struct Terms {
    entry: &'static EquipmentItem,
    price: Price,
    buyer_gives: Vec<ItemCount>,
    shop_gives: Vec<ItemCount>,
    coins_before_cp: u64,
}

/// What `buyer` pays and `shop` hands over for `qty` of `item`, checked: the shop sells it from
/// the catalog and has that many, the price is whole, the buyer can pay, the shop can make change.
fn terms(
    buyer: &Inventory,
    shop: &Inventory,
    (item, qty): (&str, u64),
) -> Result<Terms, InventoryError> {
    if qty == 0 {
        return Err(InventoryError::ZeroCount {
            item: item.to_owned(),
        });
    }
    if shop.kind != OwnerKind::Shop {
        return Err(InventoryError::NotAShop {
            owner: shop.owner.clone(),
        });
    }
    let not_for_sale = || InventoryError::NotForSale {
        shop: shop.owner.clone(),
        item: item.to_owned(),
    };
    let entry = equipment(item)
        .filter(|entry| entry.cost.is_some())
        .ok_or_else(not_for_sale)?;
    let ware = shop
        .item(item)
        .filter(|ware| ware.coin.is_none() && ware.count > 0)
        .ok_or_else(not_for_sale)?;
    if ware.count < qty {
        return Err(InventoryError::Insufficient {
            owner: shop.owner.clone(),
            item: item.to_owned(),
            have: ware.count,
            asked: qty,
        });
    }
    let price = entry
        .price_for(qty)
        .ok_or_else(|| InventoryError::UnevenBundle {
            item: item.to_owned(),
            count: qty,
            per: entry.per,
        })?;
    let coins = coin_terms(buyer, shop, price)?;
    let mut shop_gives = vec![ItemCount {
        item: item.to_owned(),
        count: qty,
    }];
    shop_gives.extend(coins.change);
    Ok(Terms {
        entry,
        price,
        buyer_gives: coins.handed,
        shop_gives,
        coins_before_cp: coins.coins_before_cp,
    })
}

/// What one payment came to: the payer's coins before and after, in copper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub(in crate::world::inventory) struct Paid {
    pub(in crate::world::inventory) coins_before_cp: u64,
    pub(in crate::world::inventory) coins_after_cp: u64,
}

/// `payer` pays `amount` to `payee` (a toll, a fare): the payer's coins for the payee's exact
/// change through [`exchange`], as a purchase's coins move. Refused whole: `zero_count`,
/// `insufficient_coin`, `no_change`, and `over_capacity` when `capacity` is given and the change
/// would load the payer past it.
pub(in crate::world::inventory) fn paying(
    (payer, payee): (&Inventory, &Inventory),
    amount: Price,
    why: &str,
    capacity: Option<Weight>,
) -> Result<(Inventory, Inventory, Vec<InventoryApplied>, Paid), InventoryError> {
    if amount.copper() == 0 {
        return Err(InventoryError::ZeroCount {
            item: "coins".to_owned(),
        });
    }
    let coins = coin_terms(payer, payee, amount)?;
    let (paid_from, paid_to, applied) =
        exchange((payer, &coins.handed), (payee, &coins.change), why)?;
    if let Some(capacity) = capacity {
        check_load(payer, &paid_from, capacity)?;
    }
    let paid = Paid {
        coins_before_cp: coins.coins_before_cp,
        coins_after_cp: coins_cp(&paid_from)?,
    };
    Ok((paid_from, paid_to, applied, paid))
}

/// `payer` pays `amount_cp` copper's worth of coins to `payee` ([`paying`]) in one locked
/// transaction; a hero's load is checked against their carrying capacity, an owner with no hero
/// sheet (a resident) has none to check. One `INVENTORY pay owner= to= cp= coins_before=
/// coins_after= why=` line, each change one `WORLD inventory_changed` line; a refusal changes
/// nothing and is one `INVENTORY pay_refused owner= to= cp= reason=` line. Answers the change
/// (both owners' inventories after it, and each change taken in `applied`).
pub(in crate::world::inventory) async fn pay_coins(
    app: &AppState,
    (payer, payee): (&str, &str),
    amount_cp: u64,
    why: &str,
    operation: &OperationKey,
) -> Result<(request::Changed, bool), InventoryError> {
    // A repeat of a payment the world applied is answered from its receipt first, whatever the
    // payer's sheet is now.
    if let Some((changed, _)) =
        store::recorded::<(request::Changed, Paid)>(app.world_book(), operation)?
    {
        return Ok((changed, true));
    }
    let result = async {
        let capacity = match capacity_of(app, payer).await {
            Ok(capacity) => Some(capacity),
            Err(InventoryError::NoCarryingCapacity { .. }) => None,
            Err(error) => return Err(error),
        };
        let book = store::inventory_book(app);
        let (from, to, words) = (payer.to_owned(), payee.to_owned(), why.to_owned());
        let key = operation.clone();
        run_blocking(
            move || {
                operations::pay(
                    &book,
                    Some(&key),
                    (&from, &to),
                    Price::from_copper(amount_cp),
                    &words,
                    capacity,
                )
            },
            InventoryError::Stopped,
        )
        .await
    }
    .await;
    match result {
        // A repeat of a payment that was applied answers its first answer and records nothing.
        Ok(store::Once {
            value: (changed, _),
            replayed: true,
        }) => Ok((changed, true)),
        Ok(store::Once {
            value: (changed, paid),
            ..
        }) => {
            record_changed(app, &changed);
            app.record_line(format!(
                "INVENTORY pay owner={} to={} cp={amount_cp} coins_before={} coins_after={} \
                 why={}",
                logged_id(payer),
                logged_id(payee),
                paid.coins_before_cp,
                paid.coins_after_cp,
                why_id(why)
            ));
            Ok((changed, false))
        }
        Err(error) => {
            app.record_line(format!(
                "INVENTORY pay_refused owner={} to={} cp={amount_cp} reason={}",
                logged_id(payer),
                logged_id(payee),
                error.key()
            ));
            Err(error)
        }
    }
}

/// `buyer` buys `qty` of `item` from `shop`, as the module doc says: both inventories after it,
/// each change taken, and what it came to. Refused whole with a typed reason.
pub(in crate::world::inventory) fn purchase(
    buyer: &Inventory,
    shop: &Inventory,
    (item, qty): (&str, u64),
    capacity: Weight,
) -> Result<(Inventory, Inventory, Vec<InventoryApplied>, Bought), InventoryError> {
    let terms = terms(buyer, shop, (item, qty))?;
    let why = format!("bought from {}", shop.owner);
    let (bought_into, sold_from, mut applied) =
        exchange((buyer, &terms.buyer_gives), (shop, &terms.shop_gives), &why)?;
    let (bought_into, unpacked) = arrange(bought_into, terms.entry, (item, qty))?;
    applied.extend(unpacked);
    let weight = check_load(buyer, &bought_into, capacity)?;
    let bought = Bought {
        owner: buyer.owner.clone(),
        shop: shop.owner.clone(),
        item: item.to_owned(),
        qty,
        price: terms.price,
        coins_before_cp: terms.coins_before_cp,
        coins_after_cp: coins_cp(&bought_into)?,
        weight,
        capacity,
    };
    Ok((bought_into, sold_from, applied, bought))
}

/// `inventory`'s owner receives `count` of the catalog item `item` from no one (a starting kit),
/// arranged as a purchase is: a pack as its contents in its own container, other goods in the
/// owner's containers as far as they have room and the rest carried, and refused `over_capacity`
/// past `capacity`. An item the catalog does not list is
/// `not_in_catalog`. Answers the inventory after it, each change taken, and what it now carries.
pub(in crate::world::inventory) fn receiving(
    inventory: &Inventory,
    (item, count): (&str, u64),
    why: &str,
    capacity: Weight,
) -> Result<(Inventory, Vec<InventoryApplied>, Weight), InventoryError> {
    let entry = equipment(item).ok_or_else(|| InventoryError::NotInCatalog {
        item: item.to_owned(),
    })?;
    let add = InventoryChange::Add {
        item: item.to_owned(),
        count,
        name: Some(entry.name.to_owned()),
        look: Some(format!("{}, {}.", entry.name, why.trim())),
        usage: Some(if entry.used_up {
            ItemUse::Consumed
        } else {
            ItemUse::Kept
        }),
        price_cp: entry.price_for(1).map(Price::copper),
        why: why.to_owned(),
    };
    let (received, mut applied) = apply_changes(inventory, &[add])?;
    let (received, unpacked) = arrange(received, entry, (item, count))?;
    applied.extend(unpacked);
    let weight = check_load(inventory, &received, capacity)?;
    Ok((received, applied, weight))
}

/// Hero `owner` gains `count` coins of `coin` ([`gaining_coins`]) as starting gold, which carrying
/// capacity never refuses: the SRD has a hero carry gear and treasure without worrying about its
/// weight unless the dungeon master asks for the carrying capacity rules (5.2.1 p. 15, Carrying
/// Objects), so a legal build is never stopped by its own equipment's weight. One `INVENTORY
/// gain_coins owner= coin= count= why= weight= capacity=` line (`why` as an id), each change one
/// `WORLD inventory_changed` line; a refusal changes nothing and is one `INVENTORY
/// gain_coins_refused owner= coin= count= reason=` line.
pub(crate) async fn gain_starting_coins(
    app: &AppState,
    owner: &str,
    coin: Denomination,
    count: u64,
    why: &str,
) -> Result<Vec<InventoryApplied>, InventoryError> {
    gain_coins_checked(app, owner, (coin, count), why, false).await
}

async fn gain_coins_checked(
    app: &AppState,
    owner: &str,
    (coin, count): (Denomination, u64),
    why: &str,
    enforce_capacity: bool,
) -> Result<Vec<InventoryApplied>, InventoryError> {
    let words = why.to_owned();
    let result = take_in(app, owner, move |inventory, capacity| {
        let capacity = if enforce_capacity {
            capacity
        } else {
            Weight::pounds(1_000_000)
        };
        gaining_coins(inventory, (coin, count), &words, capacity)
    })
    .await;
    match result {
        Ok((changed, weight, capacity)) => {
            app.record_line(format!(
                "INVENTORY gain_coins owner={} coin={} count={count} why={} weight={} capacity={}",
                logged_id(owner),
                coin.key(),
                why_id(why),
                pounds(weight),
                pounds(capacity)
            ));
            Ok(changed.applied)
        }
        Err(error) => {
            app.record_line(format!(
                "INVENTORY gain_coins_refused owner={} coin={} count={count} reason={}",
                logged_id(owner),
                coin.key(),
                error.key()
            ));
            Err(error)
        }
    }
}

/// What `change` makes of hero `owner`'s inventory with their carrying capacity, taken in whole
/// under the inventory lock (`operations::take_in`), each change one `WORLD inventory_changed`
/// line. Answers the change, what the owner now carries, and their capacity.
async fn take_in(
    app: &AppState,
    owner: &str,
    change: impl FnOnce(
        &Inventory,
        Weight,
    ) -> Result<(Inventory, Vec<InventoryApplied>, Weight), InventoryError>
    + Send
    + 'static,
) -> Result<(request::Changed, Weight, Weight), InventoryError> {
    let capacity = capacity_of(app, owner).await?;
    let book = store::inventory_book(app);
    let owner_id = owner.to_owned();
    let (changed, weight) = run_blocking(
        move || operations::take_in(&book, &owner_id, capacity, change),
        InventoryError::Stopped,
    )
    .await?;
    record_changed(app, &changed);
    Ok((changed, weight, capacity))
}

/// `why` for a log line as an id: its item id (`srd_equipment_prices::item_id`), with every run of
/// characters that are not ASCII letters or digits one `-` ("from the hero's starting equipment"
/// is `from-the-heros-starting-equipment`), cut to the id's length; `-` when nothing is left.
pub(in crate::world::inventory) fn why_id(why: &str) -> String {
    let mut id = String::new();
    for character in item_id(why).chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            id.push(character);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let mut id = id.trim_end_matches('-').to_owned();
    id.truncate(df_content::world_bible::MAXIMUM_ID_CHARS);
    let id = id.trim_end_matches('-');
    if id.is_empty() {
        "-".to_owned()
    } else {
        id.to_owned()
    }
}

/// Hero `owner` receives `count` of `item` ([`receiving`]): the starting kit's way in, with no
/// coins. One `INVENTORY receive owner= item= qty= why= weight= capacity=` line (`why` as an id:
/// its words joined by `-`, `?` when that is no id), each change one `WORLD inventory_changed`
/// line; a refusal is one `INVENTORY receive_refused owner= item= qty= reason=` line.
pub(crate) async fn receive(
    app: &AppState,
    owner: &str,
    item: &str,
    count: u64,
    why: &str,
) -> Result<Vec<InventoryApplied>, InventoryError> {
    let (item_id, words) = (item.to_owned(), why.to_owned());
    let result = take_in(app, owner, move |inventory, capacity| {
        receiving(inventory, (&item_id, count), &words, capacity)
    })
    .await;
    match result {
        Ok((changed, weight, capacity)) => {
            app.record_line(format!(
                "INVENTORY receive owner={} item={} qty={count} why={} weight={} capacity={}",
                logged_id(owner),
                logged_id(item),
                why_id(why),
                pounds(weight),
                pounds(capacity)
            ));
            Ok(changed.applied)
        }
        Err(error) => {
            app.record_line(format!(
                "INVENTORY receive_refused owner={} item={} qty={count} reason={}",
                logged_id(owner),
                logged_id(item),
                error.key()
            ));
            Err(error)
        }
    }
}

/// `buyer` (a hero's character id) buys `qty` of `item` from `shop` (its keeper's id): coins and
/// goods move together through the deal's exchange, or nothing moves. One `INVENTORY buy owner=
/// item= qty= from= to= coins_before= coins_after= weight= capacity=` line (coins in copper,
/// weights in pounds), each change one `WORLD inventory_changed` line; a refusal is one `INVENTORY
/// buy_refused owner= item= qty= from= reason=` line.
pub(crate) async fn buy(
    app: &AppState,
    (claim, operation): (Option<FenceClaim>, Option<OperationKey>),
    buyer: &str,
    shop: &str,
    item: &str,
    qty: u32,
) -> Result<Bought, InventoryError> {
    // A repeat of a purchase the world applied is answered from its receipt first, whatever the
    // buyer's sheet or the shop is now.
    if let Some(key) = &operation
        && let Some((_, bought)) =
            store::recorded::<(request::Changed, Bought)>(app.world_book(), key)?
    {
        return Ok(bought);
    }
    let result = async {
        let capacity = capacity_of(app, buyer).await?;
        let book = store::inventory_book_claimed(app, claim);
        let (buyer_id, shop_id, item_id) = (buyer.to_owned(), shop.to_owned(), item.to_owned());
        run_blocking(
            move || {
                operations::buy(
                    &book,
                    operation.as_ref(),
                    (&buyer_id, &shop_id),
                    (&item_id, u64::from(qty)),
                    capacity,
                )
            },
            InventoryError::Stopped,
        )
        .await
    }
    .await;
    match result {
        // A repeat of a purchase that was applied answers its first answer and records nothing.
        Ok(store::Once {
            value: (_, bought),
            replayed: true,
        }) => Ok(bought),
        Ok(store::Once {
            value: (changed, bought),
            ..
        }) => {
            record_changed(app, &changed);
            app.record_line(format!(
                "INVENTORY buy owner={} item={} qty={qty} from={} to={} coins_before={} \
                 coins_after={} weight={} capacity={}",
                logged_id(buyer),
                logged_id(item),
                logged_id(shop),
                logged_id(buyer),
                bought.coins_before_cp,
                bought.coins_after_cp,
                pounds(bought.weight),
                pounds(bought.capacity)
            ));
            Ok(bought)
        }
        Err(error) => {
            app.record_line(format!(
                "INVENTORY buy_refused owner={} item={} qty={qty} from={} reason={}",
                logged_id(buyer),
                logged_id(item),
                logged_id(shop),
                error.key()
            ));
            Err(error)
        }
    }
}

/// What the world answered a purchase named `key` when it applied it, none when it has not (and
/// `OperationReused` when the id was used for another request): read from its receipt, so a repeat
/// is answered whatever the shop or the buyer are now.
pub(crate) fn recorded_buy(
    app: &AppState,
    key: &OperationKey,
) -> Result<Option<Bought>, InventoryError> {
    Ok(
        store::recorded::<(request::Changed, Bought)>(app.world_book(), key)?
            .map(|(_, bought)| bought),
    )
}
