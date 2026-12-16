//! Hero inventory, coin formatting, encumbrance/load projection, shop stock views, and Bag
//! actions (`SeatAction::Bag`).

use std::sync::Arc;

use df_playground::pages::wire::{
    BagAct, BagDone, BagItem, BagLoad, ContainerShown, ShopShown, StockShown, Ware,
};
use df_rules::coins::{Denomination, Price};

use super::error::PagesError;
use super::in_library;
use super::people::{listener_ids, people_of};
use crate::blocking::run_blocking;
use crate::seat::key::SeatCaller;
use crate::seat::request::SeatError;
use crate::state::AppState;
use crate::world::InventoryItem;
use crate::world::document::WorldDocument;
use crate::world::inventory::{
    BagView, InventoryError, ShopView, coins_in, counting_coin, exact_coins, purse_of,
};

/// `total_cp` copper pieces in `coin`'s terms: "32 sp", with the copper left over when it does
/// not divide ("32 sp 4 cp").
fn in_coin(total_cp: u64, coin: Denomination) -> String {
    let each = coin.copper().max(1);
    let (whole, rest) = (total_cp / each, total_cp % each);
    match (whole, rest) {
        (_, 0) => format!("{whole} {}", coin.key()),
        (0, _) => format!("{rest} cp"),
        _ => format!("{whole} {} {rest} cp", coin.key()),
    }
}

/// What the coins of `owner`'s `inventory` come to, in its counting coin; none when it holds no
/// coin.
fn purse_words(owner: &str, inventory: &[InventoryItem]) -> Option<String> {
    let coin = counting_coin(inventory)?;
    let total_cp = purse_of(owner, coins_in(inventory)).ok()?.total_copper()?;
    Some(in_coin(total_cp, coin))
}

/// What a carried item is worth in words: a coin by its own denomination, a priced ware by its
/// price in the owner's coin.
fn worth_of(item: &InventoryItem, coin: Option<Denomination>) -> Option<String> {
    match (item.coin, item.price_cp) {
        (Some(held), _) => Some(format!("{} {}", item.count, held.key())),
        (None, Some(price)) => Some(format!(
            "{} each",
            in_coin(price, coin.unwrap_or(Denomination::Cp))
        )),
        (None, None) => None,
    }
}

/// What the character carries, from the inventory API, and what their coins come to.
pub(crate) fn items_of(
    state: &AppState,
    world: &WorldDocument,
    hero: &str,
) -> (Vec<BagItem>, Option<String>) {
    let inventory = crate::world::inventory::inventory_in(world, hero);
    let coin = counting_coin(&inventory);
    let purse = purse_words(hero, &inventory);
    let items = inventory
        .into_iter()
        .filter(|item| item.count > 0)
        .map(|item| BagItem {
            picture: in_library(state, crate::world::sheet_name(hero, &item.id)),
            kept: item.usage == crate::world::ItemUse::Kept,
            worth: worth_of(&item, coin),
            weight: None,
            stowed: None,
            id: item.id,
            name: item.name,
            look: item.look,
            count: item.count,
        })
        .collect();
    (items, purse)
}

/// The words of a price: in the largest of gold, silver and copper that makes it exactly ("1 gp",
/// "5 sp", "4 cp"; SRD p.89). The Shop page and a purchase's answer both word prices so.
pub(crate) fn price_words(copper: u64) -> String {
    [Denomination::Gp, Denomination::Sp]
        .into_iter()
        .find(|coin| copper >= coin.copper() && copper.is_multiple_of(coin.copper()))
        .map_or_else(|| format!("{copper} cp"), |coin| in_coin(copper, coin))
}

/// What each carried thing of `items` weighs and where it is packed, from the bag `bag`.
pub(crate) fn weigh_items(items: &mut [BagItem], bag: &BagView) {
    for item in items {
        let lines: Vec<_> = bag
            .lines
            .iter()
            .filter(|line| line.item == item.id)
            .collect();
        let unit = lines.iter().find_map(|line| line.unit_weight);
        let total = lines.iter().filter_map(|line| line.weight).try_fold(
            df_rules::srd_equipment_prices::Weight::ZERO,
            |sum, weight| sum.checked_add(weight),
        );
        item.weight = match (unit, total) {
            (Some(unit), Some(total)) if item.count > 1 => Some(format!("{unit} each, {total}")),
            (Some(unit), _) => Some(unit.to_string()),
            _ => None,
        };
        let packed: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.container.as_deref())
            .filter_map(|container| {
                bag.containers
                    .iter()
                    .find(|known| known.container == container)
                    .map(|known| known.name.as_str())
            })
            .collect();
        item.stowed = (!packed.is_empty()).then(|| format!("In the {}", packed.join(" and the ")));
    }
}

/// The load of the bag `bag`: the total against the capacity and each container against its room.
pub(crate) fn load_of(bag: &BagView) -> BagLoad {
    BagLoad {
        weight: bag.weight.to_string(),
        capacity: bag.capacity.map(|capacity| capacity.to_string()),
        over: bag.capacity.is_some_and(|capacity| bag.weight > capacity),
        containers: bag
            .containers
            .iter()
            .map(|container| ContainerShown {
                id: container.container.clone(),
                name: container.name.clone(),
                count: container.count,
                load: container.load.to_string(),
                capacity: container
                    .weight_capacity
                    .map(|capacity| capacity.to_string()),
                full: container
                    .weight_capacity
                    .is_some_and(|capacity| container.load >= capacity)
                    || container
                        .shares
                        .as_ref()
                        .is_some_and(|shares| shares.used >= shares.most),
                shares: container
                    .shares
                    .as_ref()
                    .map(|shares| format!("{} of {}", shares.used, shares.most)),
            })
            .collect(),
        unweighed: bag
            .unweighed
            .iter()
            .map(|id| {
                bag.lines
                    .iter()
                    .find(|line| line.item == *id)
                    .map_or_else(|| id.clone(), |line| line.name.clone())
            })
            .collect(),
    }
}

/// The hero's bag (`world::inventory::bag_view`), or none before they have an inventory. Another
/// refusal is one `SEAT pages_bag_refused` line and no load.
pub(crate) async fn bag_of(
    state: &AppState,
    world: &WorldDocument,
    seat: u64,
    hero: &str,
) -> Option<BagView> {
    match crate::world::inventory::bag_view_in(state, world, hero).await {
        Ok(bag) => Some(bag),
        Err(InventoryError::UnknownOwner { .. }) => None,
        Err(error) => {
            state.record_line(format!(
                "SEAT pages_bag_refused seat={seat} reason={}",
                error.key()
            ));
            None
        }
    }
}

/// The shop `view` as the phone shows it, its keeper named as the hero knows them.
pub(crate) fn shop_shown(view: ShopView, keeper: String) -> ShopShown {
    ShopShown {
        id: view.keeper,
        keeper,
        lines: view
            .lines
            .into_iter()
            .map(|line| StockShown {
                price: if line.per > 1 {
                    format!("{} for {}", price_words(line.price.copper()), line.per)
                } else {
                    price_words(line.price.copper())
                },
                weight: line.unit_weight.map(|weight| weight.to_string()),
                item: line.item,
                name: line.name,
                in_stock: line.in_stock,
                per: line.per,
                buyable: line.buyable,
            })
            .collect(),
    }
}

/// The shops among the people `here` (`world::inventory::shop_view`: a keeper whose inventory is
/// a shop), each named as the hero knows its keeper.
pub(crate) async fn shops_of(
    state: &Arc<AppState>,
    world: &WorldDocument,
    hero: &str,
    here: Vec<String>,
) -> Vec<ShopShown> {
    let mut views = Vec::new();
    for id in here {
        if let Ok(view) = crate::world::inventory::shop_view_in(world, &id) {
            views.push(view);
        }
    }
    let ids = views.iter().map(|view| view.keeper.clone()).collect();
    let named = people_of(state, hero, ids).await;
    views
        .into_iter()
        .map(|view| {
            let keeper = named
                .iter()
                .find(|person| person.id == view.keeper)
                .map_or_else(|| view.keeper.clone(), |person| person.name.clone());
            shop_shown(view, keeper)
        })
        .collect()
}

/// The wares the keepers `keepers` sell, each with its price in the keeper's coin.
pub(crate) fn wares_of(world: &WorldDocument, keepers: &[String]) -> Vec<Ware> {
    keepers
        .iter()
        .flat_map(|keeper| {
            let stock = crate::world::inventory::inventory_in(world, keeper);
            let coin = counting_coin(&stock).unwrap_or(Denomination::Cp);
            stock
                .into_iter()
                .filter(|item| item.count > 0 && item.coin.is_none())
                .filter_map(move |item| {
                    let price = item.price_cp?;
                    Some(Ware {
                        keeper: keeper.clone(),
                        id: item.id,
                        name: item.name,
                        price: format!("{} each", in_coin(price, coin)),
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What a seat's hands did with a thing, as its audit word.
fn bag_word(act: &BagAct) -> &'static str {
    match act {
        BagAct::Use { .. } => "use",
        BagAct::Drop { .. } => "drop",
        BagAct::Give { .. } => "give",
        BagAct::Sell { .. } => "sell",
    }
}

/// The terms `hero` offers `to` for one of `item`: nothing back for a gift; for a sale, the
/// buyer's coins that make its price exactly (`world::inventory::exact_coins`: no change is given
/// in a deal).
fn offer_terms(
    state: &AppState,
    (item, to): (&InventoryItem, &str),
    sell: bool,
) -> Result<Vec<crate::world::ItemCount>, PagesError> {
    if !sell {
        return Ok(Vec::new());
    }
    let price = item.price_cp.ok_or_else(|| PagesError::NoPrice {
        item: item.id.clone(),
    })?;
    let purse = crate::world::inventory_of(state, to);
    if counting_coin(&purse).is_none() {
        return Err(PagesError::NoCoin { to: to.to_owned() });
    }
    exact_coins(to, &purse, Price::from_copper(price))
        .map_err(|cause| PagesError::Inventory { cause })?
        .ok_or_else(|| PagesError::NoExactCoin { to: to.to_owned() })
}

/// What the seat's hands do (`SeatAction::Bag`) with a thing its character carries. Using one
/// (used up unless it is kept) or dropping one changes the bag at once, with a line in the story.
/// Giving or selling one opens terms with someone present (`world::settle_deal`, the deal's one
/// transfer once they take it in their own line) and puts the offer in the seat's inbox as its
/// talk to them, so the table hands them the turn. One `SEAT bag seat= act= item=` line.
pub(crate) async fn bag_act(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    said: u64,
    act: BagAct,
) -> Result<BagDone, PagesError> {
    let result = async {
        let (seat, hero) = (caller.seat(), caller.character()?.to_owned());
        // The seat's `said` names a use or a drop to the world, with who holds it and what it
        // asks: a repeat (after a lost answer or a restart) is answered from the first and moves
        // nothing, even when the thing is no longer carried.
        let operation = match &act {
            BagAct::Use { item } | BagAct::Drop { item } => Some(
                crate::world::document::OperationKey::new(
                    &format!("seat-{seat}-said-{said}"),
                    "bag",
                    &caller.record.key,
                    &(bag_word(&act), item),
                )
                .map_err(|_| InventoryError::InvalidOperation)
                .map_err(|cause| PagesError::Inventory { cause })?
                .ordered_by_said(said),
            ),
            BagAct::Give { .. } | BagAct::Sell { .. } => None,
        };
        if let Some(operation) = &operation
            && let Some(applied) = crate::world::recorded_change(state, operation)
                .map_err(|cause| PagesError::Inventory { cause })?
        {
            return Ok(BagDone {
                count: applied.first().map_or(0, |applied| applied.after),
                offered: false,
            });
        }
        if !state
            .world_book()
            .snapshot()
            .inventories
            .contains_key(&hero)
        {
            let _ = crate::creation::hydrate_missing_hero_inventory(state, &hero).await;
        }
        let (reader, owner) = (Arc::clone(state), hero.clone());
        let held = run_blocking(
            move || Ok::<_, ()>(crate::world::inventory_of(&reader, &owner)),
            (),
        )
        .await
        .unwrap_or_default();
        let wanted = match &act {
            BagAct::Use { item }
            | BagAct::Drop { item }
            | BagAct::Give { item, .. }
            | BagAct::Sell { item, .. } => item.clone(),
        };
        let item = held
            .into_iter()
            .find(|held| held.id == wanted && held.count > 0)
            .ok_or_else(|| PagesError::NotCarried {
                item: wanted.clone(),
            })?;
        let name = crate::seat::routes::hero_name(state, &hero).await;
        state.record_line(format!(
            "SEAT bag seat={seat} act={} item={}",
            bag_word(&act),
            item.id
        ));
        let done = match act {
            BagAct::Use { .. } | BagAct::Drop { .. } => {
                let using = matches!(act, BagAct::Use { .. });
                // A dropped thing goes onto the ground of the place, where it can be picked back
                // up; a used one is used up, unless it is kept (a tool).
                // The seat's claim is made before the work and checked again where the change is
                // committed; the commit waits on the owner, so it runs off the async workers.
                let claim = match state.engine() {
                    Ok(engine) => Some(engine.seat_claim(seat).await.map_err(SeatError::from)?),
                    Err(_) => None,
                };
                let operation = operation.ok_or(PagesError::NothingShown)?;
                let (writer, owner, item_id) = (Arc::clone(state), hero.clone(), item.id.clone());
                let applied = match (using, item.usage == crate::world::ItemUse::Kept) {
                    (true, true) => None,
                    (true, false) => Some(
                        run_blocking(
                            move || {
                                crate::world::change_own(
                                    &writer,
                                    &owner,
                                    crate::world::InventoryChange::Consume {
                                        item: item_id,
                                        count: 1,
                                        why: "used".to_owned(),
                                    },
                                    (claim, Some(operation)),
                                )
                            },
                            crate::world::InventoryError::Stopped,
                        )
                        .await,
                    ),
                    (false, _) => Some(
                        run_blocking(
                            move || {
                                crate::world::drop_own(
                                    &writer,
                                    &owner,
                                    &item_id,
                                    1,
                                    (claim, Some(operation)),
                                )
                            },
                            crate::world::InventoryError::Stopped,
                        )
                        .await,
                    ),
                };
                let count = match applied {
                    Some(applied) => applied
                        .map_err(|cause| PagesError::Inventory { cause })?
                        .first()
                        .map_or(item.count, |applied| applied.after),
                    None => item.count,
                };
                let verb = if using { "uses" } else { "drops" };
                state
                    .seats()
                    .hear(None, &format!("{name} {verb} the {}.", item.name));
                BagDone {
                    count,
                    offered: false,
                }
            }
            BagAct::Give { ref to, .. } | BagAct::Sell { ref to, .. } => {
                let present = listener_ids(state).await;
                if !present.contains(to) {
                    return Err(SeatError::UnknownListener { to: to.clone() }.into());
                }
                // Terms already open with them are answered first (or countered in a line).
                if state.deals().between(&hero, to).is_some() {
                    return Err(PagesError::OfferOpen { to: to.clone() });
                }
                let selling = matches!(act, BagAct::Sell { .. });
                let deal = crate::world::DealRecord {
                    with: to.clone(),
                    state: crate::world::DealState::Offer,
                    gives: vec![crate::world::ItemCount {
                        item: item.id.clone(),
                        count: 1,
                    }],
                    gets: offer_terms(state, (&item, to), selling)?,
                };
                if let Some(detail) = crate::world::deal_miss(state, &hero, &deal, &present) {
                    return Err(PagesError::OfferRefused { detail });
                }
                // The terms are opened here, in code, exactly as the Bag gave them; the story says
                // so, and no line goes to a judge that could read other terms into it. They take
                // or turn down the open terms in their own next line.
                crate::world::settle_deal(state, &hero, &deal, &present);
                let other = crate::seat::routes::hero_name(state, to).await;
                let words = if selling {
                    format!("{name} offers {other} the {} for its price.", item.name)
                } else {
                    format!("{name} offers {other} the {}.", item.name)
                };
                state.seats().hear(None, &words);
                BagDone {
                    count: item.count,
                    offered: true,
                }
            }
        };
        Ok::<_, PagesError>(done)
    }
    .await;
    if let Err(error) = &result {
        state.record_line(format!("SEAT bag_refused error={}", error.error_key()));
    }
    result
}
