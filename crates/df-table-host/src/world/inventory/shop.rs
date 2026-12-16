//! Shop stocking, repricing of kept wares, and change-making till setup.

use serde::{Deserialize, Serialize};

use super::operations;
use super::request::{self, InventoryError};
use super::routes::record_refused;
use super::store;
use super::types::{Inventory, InventoryItem, OwnerKind, logged_id};
use crate::state::AppState;

/// What a trader of a designed place has in stock: their wares and the coin they pay with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShopStock {
    pub owner: String,
    pub wares: Vec<InventoryItem>,
    #[serde(default)]
    pub coin: Option<InventoryItem>,
}

/// What becomes of a trader's kept stock when they are met again.
enum Kept {
    /// Every ware has its price and the place shows no ware they lack: the stock stands.
    AsItIs,
    /// Wares without a price were given one (the rules' price, else the current design's), and
    /// wares the place shows them selling that they did not hold were added: the items, how many
    /// were priced and how many added.
    Changed {
        items: Vec<InventoryItem>,
        repriced: usize,
        added: usize,
    },
    /// A ware no price is known for: the stock is not kept.
    Stale,
}

/// `kept`, a trader's stored stock, with a price for each ware that has none (stock kept from
/// before wares had prices): the rules' price of the item, else the price `shop` (the design of
/// the place now) names for it. The coin, and every coin of its till, is no ware and has no price.
/// A ware `shop` shows that the stock has never held is added as the design stocks it, so what the
/// plate shows them selling can be sold; a ware held (even sold out) keeps its count.
fn repriced(kept: Inventory, shop: &ShopStock) -> Kept {
    let coin = shop.coin.as_ref().map(|coin| coin.id.as_str());
    let mut count = 0;
    let mut items = Vec::with_capacity(kept.items.len());
    for item in kept.items {
        if item.price_cp.is_some() || item.coin.is_some() || Some(item.id.as_str()) == coin {
            items.push(item);
            continue;
        }
        let ruled = df_rules::srd_equipment_prices::price_cp(&item.id).map(|price| price.copper());
        let designed = shop
            .wares
            .iter()
            .find(|ware| ware.id == item.id)
            .and_then(|ware| ware.price_cp);
        let Some(price) = ruled.or(designed) else {
            return Kept::Stale;
        };
        count += 1;
        items.push(InventoryItem {
            price_cp: Some(price),
            ..item
        });
    }
    let missing: Vec<InventoryItem> = shop
        .wares
        .iter()
        .filter(|ware| !items.iter().any(|held| held.id == ware.id))
        .cloned()
        .collect();
    let added = missing.len();
    items.extend(missing);
    if count == 0 && added == 0 {
        Kept::AsItIs
    } else {
        Kept::Changed {
            items,
            repriced: count,
            added,
        }
    }
}

/// Gives `owner` a till that can make change (`operations::till`: its coins topped up to the
/// till's, an inventory made when it has none), so a keeper or a fare-taker who takes money gives
/// change from their own purse (`planning/town-to-tomb.md` part C, Change). One `INVENTORY till
/// owner= added_cp=` line, or `INVENTORY till_refused owner= reason=`. Blocking.
pub(in crate::world) fn give_till(
    app: &AppState,
    owner: &str,
) -> Result<request::Changed, InventoryError> {
    match operations::till(&store::inventory_book(app), owner) {
        Ok((changed, added_cp)) => {
            app.record_line(format!(
                "INVENTORY till owner={} added_cp={added_cp}",
                logged_id(owner)
            ));
            Ok(changed)
        }
        Err(error) => {
            app.record_line(format!(
                "INVENTORY till_refused owner={} reason={}",
                logged_id(owner),
                error.key()
            ));
            Err(error)
        }
    }
}

/// Makes `shop`'s owner a shop holding its wares and coin, through the inventory's set, once: an
/// owner who already has an inventory (a trader met again) keeps it (`WORLD shop_kept owner=`),
/// its wares without a price priced (`WORLD shop_repriced owner= items=`) and the wares the place
/// now shows them selling that they never held added (`WORLD shop_wares_added owner= items=`), or,
/// when a ware has no price to give, stocked afresh. Either way the trader keeps a till that can
/// make change ([`give_till`]).
/// One `WORLD shop_stocked owner= items= coins=` line, or a `WORLD refused verb=inventory_stock`
/// line when the stock is refused. Blocking.
pub fn stock_shop(app: &AppState, shop: ShopStock) {
    let owner = shop.owner.clone();
    if stock_wares(app, shop) {
        // A refused till is its own line; the stock stands.
        let _ = give_till(app, &owner);
    }
}

/// The stock of [`stock_shop`]; whether the trader has one now.
fn stock_wares(app: &AppState, shop: ShopStock) -> bool {
    let book = store::inventory_book(app);
    match store::read_inventory(&book, &shop.owner) {
        Ok(kept) => match repriced(kept, &shop) {
            Kept::AsItIs => {
                app.record_line(format!("WORLD shop_kept owner={}", logged_id(&shop.owner)));
                return true;
            }
            Kept::Changed {
                items,
                repriced: count,
                added,
            } => {
                let request = request::SetRequest {
                    owner: shop.owner.clone(),
                    kind: OwnerKind::Shop,
                    items,
                    operation: None,
                };
                return match operations::set(&book, None, request) {
                    Ok(_) => {
                        if count > 0 {
                            app.record_line(format!(
                                "WORLD shop_repriced owner={} items={count}",
                                logged_id(&shop.owner)
                            ));
                        }
                        if added > 0 {
                            app.record_line(format!(
                                "WORLD shop_wares_added owner={} items={added}",
                                logged_id(&shop.owner)
                            ));
                        }
                        true
                    }
                    Err(error) => {
                        record_refused(app, "stock", &error);
                        false
                    }
                };
            }
            // Stock that cannot be priced is not kept: the trader is stocked afresh below.
            Kept::Stale => {}
        },
        Err(InventoryError::UnknownOwner { .. }) => {}
        Err(error) => {
            record_refused(app, "stock", &error);
            return false;
        }
    }
    let coins = shop.coin.as_ref().map_or(0, |coin| coin.count);
    let items: Vec<InventoryItem> = shop.wares.into_iter().chain(shop.coin).collect();
    let stocked = items.len();
    let request = request::SetRequest {
        owner: shop.owner,
        kind: OwnerKind::Shop,
        items,
        operation: None,
    };
    let owner = request.owner.clone();
    match operations::set(&book, None, request) {
        Ok(_) => {
            app.record_line(format!(
                "WORLD shop_stocked owner={} items={stocked} coins={coins}",
                logged_id(&owner)
            ));
            true
        }
        Err(error) => {
            record_refused(app, "stock", &error);
            false
        }
    }
}
