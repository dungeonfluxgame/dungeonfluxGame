//! Coin purses, exact change, shop tills, and agreed-deal coin transfers.

use serde::Serialize;

use df_rules::coins::{CoinError, Coins, Denomination, Price};
use df_rules::srd_equipment_prices::Weight;

use super::weight::{check_load, overflow};
use crate::world::inventory::{
    Inventory, InventoryApplied, InventoryChange, InventoryError, InventoryItem, ItemCount,
    ItemUse, apply_changes,
};

/// The coins among `items`: each coin item's denomination and count.
pub(crate) fn coins_in(items: &[InventoryItem]) -> impl Iterator<Item = (Denomination, u64)> + '_ {
    items
        .iter()
        .filter_map(|item| item.coin.map(|coin| (coin, item.count)))
}

/// The coin `items` counts its money in: the most valuable denomination it holds at least one of.
/// The Shop page, the Bag and the judge's prices all quote in it.
pub(crate) fn counting_coin(items: &[InventoryItem]) -> Option<Denomination> {
    coins_in(items)
        .filter(|(_, count)| *count > 0)
        .map(|(coin, _)| coin)
        .max_by_key(|coin| coin.copper())
}

/// `coins` (denomination and count) as one purse of `owner`'s; `overflow` past u64.
pub(crate) fn purse_of(
    owner: &str,
    coins: impl IntoIterator<Item = (Denomination, u64)>,
) -> Result<Coins, InventoryError> {
    coins
        .into_iter()
        .try_fold(Coins::default(), |purse, (coin, count)| {
            purse.with_added(coin, count)
        })
        .map_err(|_| overflow(owner, "coins"))
}

/// The copper value of `inventory`'s coins.
pub(in crate::world::inventory) fn coins_cp(inventory: &Inventory) -> Result<u64, InventoryError> {
    purse_cp(&inventory.owner, &inventory.items)
}

/// The coin items of `items` that hand over `coins`: of each denomination, its items in held
/// order, as many of each as it holds.
fn coin_items(items: &[InventoryItem], coins: Coins) -> Vec<ItemCount> {
    let mut named = Vec::new();
    for denomination in Denomination::ALL {
        let mut owed = coins.count(denomination);
        for item in items.iter().filter(|item| item.coin == Some(denomination)) {
            let count = owed.min(item.count);
            if count > 0 {
                named.push(ItemCount {
                    item: item.id.clone(),
                    count,
                });
                owed -= count;
            }
        }
    }
    named
}

/// The coin items of `owner`'s `items` that make exactly `price` in the fewest coins
/// (`Coins::exact`); none when its coins cannot make it exactly (no change is given back).
pub(crate) fn exact_coins(
    owner: &str,
    items: &[InventoryItem],
    price: Price,
) -> Result<Option<Vec<ItemCount>>, InventoryError> {
    let exact = purse_of(owner, coins_in(items))?
        .exact(price)
        .map_err(|_| overflow(owner, "coins"))?;
    Ok(exact.map(|coins| coin_items(items, coins)))
}

/// The coin `id` is for an owner holding `held`: the held item's coin, else the coin a standard
/// coin id names (`copper-piece`, [`standard_coin_of`]), so an amount said in a coin the owner
/// does not hold is still that coin; none for goods.
pub(crate) fn coin_of(held: &[InventoryItem], id: &str) -> Option<Denomination> {
    match held.iter().find(|item| item.id == id) {
        Some(item) => item.coin,
        None => standard_coin_of(id),
    }
}

/// The copper value of the coins of `owner`, who holds `held`.
pub(crate) fn purse_cp(owner: &str, held: &[InventoryItem]) -> Result<u64, InventoryError> {
    purse_of(owner, coins_in(held))?
        .total_copper()
        .ok_or_else(|| overflow(owner, "coins"))
}

/// `items`, one side of a deal of `owner` (who holds `held`), as its goods and the copper value of
/// its coins ([`coin_of`]): `overflow` past u64.
pub(crate) fn goods_and_coins(
    owner: &str,
    held: &[InventoryItem],
    items: &[ItemCount],
) -> Result<(Vec<ItemCount>, u64), InventoryError> {
    let mut goods = Vec::new();
    let mut coins = Vec::new();
    for named in items {
        match coin_of(held, &named.item) {
            Some(coin) => coins.push((coin, named.count)),
            None => goods.push(named.clone()),
        }
    }
    let coins_cp = purse_of(owner, coins)?
        .total_copper()
        .ok_or_else(|| overflow(owner, "coins"))?;
    Ok((goods, coins_cp))
}

/// What an agreed deal paid in coins ([`deal_transfers`]): who paid the copper the coins named
/// came to, net; the coins handed over and the change back, in copper; and the payer's coins
/// before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub(in crate::world::inventory) struct DealPaid {
    pub(in crate::world::inventory) payer: String,
    pub(in crate::world::inventory) cp: u64,
    pub(in crate::world::inventory) handed_cp: u64,
    pub(in crate::world::inventory) change_cp: u64,
    pub(in crate::world::inventory) coins_before_cp: u64,
}

/// What an agreed deal moves ([`deal_transfers`]): the items one side hands the other each way,
/// and the payment, when coins moved.
pub(in crate::world::inventory) struct DealTransfers {
    pub(in crate::world::inventory) a_gives: Vec<ItemCount>,
    pub(in crate::world::inventory) b_gives: Vec<ItemCount>,
    pub(in crate::world::inventory) paid: Option<DealPaid>,
}

/// What an agreed deal between `a` and `b` moves: each side's goods as named, and the coins named
/// on both sides netted into one payment by the side that owes more, made by the change rule
/// ([`coin_terms`]: the payer's coins for the amount, the payee's exact change back), whatever
/// coin the terms named it in. The payment is none when the coins named each way are worth the
/// same. Refused `insufficient_coin`, `no_change` or `overflow`; nothing is moved here.
pub(in crate::world::inventory) fn deal_transfers(
    (a, a_gives): (&Inventory, &[ItemCount]),
    (b, b_gives): (&Inventory, &[ItemCount]),
) -> Result<DealTransfers, InventoryError> {
    let (mut a_list, a_cp) = goods_and_coins(&a.owner, &a.items, a_gives)?;
    let (mut b_list, b_cp) = goods_and_coins(&b.owner, &b.items, b_gives)?;
    let (payer, payee, cp) = match a_cp.cmp(&b_cp) {
        std::cmp::Ordering::Equal => {
            return Ok(DealTransfers {
                a_gives: a_list,
                b_gives: b_list,
                paid: None,
            });
        }
        std::cmp::Ordering::Greater => (a, b, a_cp - b_cp),
        std::cmp::Ordering::Less => (b, a, b_cp - a_cp),
    };
    let coins = coin_terms(payer, payee, Price::from_copper(cp))?;
    let paid = DealPaid {
        payer: payer.owner.clone(),
        cp,
        handed_cp: cp + coins.change_cp,
        change_cp: coins.change_cp,
        coins_before_cp: coins.coins_before_cp,
    };
    if payer.owner == a.owner {
        a_list.extend(coins.handed);
        b_list.extend(coins.change);
    } else {
        b_list.extend(coins.handed);
        a_list.extend(coins.change);
    }
    Ok(DealTransfers {
        a_gives: a_list,
        b_gives: b_list,
        paid: Some(paid),
    })
}

/// The coins of a payment of `price` from `payer` to `payee`: the coin items the payer hands over
/// (the SRD change rule, `Coins::pay`), the coin items of the payee's exact change, and the
/// payer's coins before, in copper.
pub(super) struct CoinTerms {
    pub(super) handed: Vec<ItemCount>,
    pub(super) change: Vec<ItemCount>,
    pub(super) change_cp: u64,
    pub(super) coins_before_cp: u64,
}

/// What `payer` hands `payee` for `price` and the change `payee` gives back: `insufficient_coin`
/// when the payer's coins are short, `no_change` when the payee's coins cannot make the change.
pub(super) fn coin_terms(
    payer: &Inventory,
    payee: &Inventory,
    price: Price,
) -> Result<CoinTerms, InventoryError> {
    let purse = purse_of(&payer.owner, coins_in(&payer.items))?;
    let coins_before_cp = coins_cp(payer)?;
    let payment = purse.pay(price).map_err(|error| match error {
        CoinError::Insufficient { cost_cp, purse_cp } => InventoryError::InsufficientCoin {
            owner: payer.owner.clone(),
            cost_cp,
            purse_cp,
        },
        CoinError::Overflow => overflow(&payer.owner, "coins"),
    })?;
    let no_change = || InventoryError::NoChange {
        shop: payee.owner.clone(),
        change_cp: payment.change_cp,
    };
    let change = exact_coins(
        &payee.owner,
        &payee.items,
        Price::from_copper(payment.change_cp),
    )?
    .ok_or_else(no_change)?;
    Ok(CoinTerms {
        handed: coin_items(&payer.items, payment.handed),
        change,
        change_cp: payment.change_cp,
        coins_before_cp,
    })
}

/// The least of each coin a till holds, so its keeper can make change (`planning/town-to-tomb.md`
/// part C, Change): 20 copper and 20 silver pieces make every change below a gold piece twice
/// over, and 10 gold pieces every change below a platinum piece (SRD p.89 coin values). The SRD
/// sets no purse for a keeper; this is the table's own rule.
const TILL: [(Denomination, u64); 3] = [
    (Denomination::Cp, 20),
    (Denomination::Sp, 20),
    (Denomination::Gp, 10),
];

/// `items` with each coin of [`TILL`] it holds less of topped up to the till's count: added to the
/// first item of that coin, else as a new standard coin item ([`standard_coin`]); a coin whose
/// standard id names another item is left as it is. Answers the items and the copper added.
pub(in crate::world::inventory) fn with_till(
    mut items: Vec<InventoryItem>,
) -> (Vec<InventoryItem>, u64) {
    let mut added_cp: u64 = 0;
    for (coin, least) in TILL {
        let held: u64 = coins_in(&items)
            .filter(|(held, _)| *held == coin)
            .map(|(_, count)| count)
            .fold(0, u64::saturating_add);
        let wanted = least.saturating_sub(held);
        if wanted == 0 {
            continue;
        }
        let (id, name) = standard_coin(coin);
        match items.iter().position(|item| item.coin == Some(coin)) {
            Some(at) => items[at].count = items[at].count.saturating_add(wanted),
            None if items.iter().any(|item| item.id == id) => continue,
            None => items.push(InventoryItem {
                id: id.to_owned(),
                name: name.to_owned(),
                look: format!("{name}, the till's change."),
                usage: ItemUse::Consumed,
                count: wanted,
                price_cp: None,
                coin: Some(coin),
            }),
        }
        added_cp = added_cp.saturating_add(wanted.saturating_mul(coin.copper()));
    }
    (items, added_cp)
}

/// The coin a standard coin item id names (`gold-piece`), if it is one.
pub fn standard_coin_of(id: &str) -> Option<Denomination> {
    Denomination::ALL
        .into_iter()
        .find(|coin| standard_coin(*coin).0 == id)
}

/// The id of the standard coin item of `coin` (`copper-piece`).
pub(in crate::world::inventory) fn standard_coin_id(coin: Denomination) -> &'static str {
    standard_coin(coin).0
}

/// The standard coin item of `coin` (SRD p.89 coin names): its id, and its name.
fn standard_coin(coin: Denomination) -> (&'static str, &'static str) {
    match coin {
        Denomination::Cp => ("copper-piece", "Copper Pieces"),
        Denomination::Sp => ("silver-piece", "Silver Pieces"),
        Denomination::Ep => ("electrum-piece", "Electrum Pieces"),
        Denomination::Gp => ("gold-piece", "Gold Pieces"),
        Denomination::Pp => ("platinum-piece", "Platinum Pieces"),
    }
}

/// `inventory`'s owner gains `count` coins of `coin`: added to the first coin item of that coin
/// they hold (a count of none included), else to a new standard coin item ([`standard_coin`]).
/// Coins weigh 1/50 lb each (SRD p.89), so the load is checked as for any gain (`over_capacity`).
/// An item with the standard id that is not that coin is `coin_mismatch`.
pub(in crate::world::inventory) fn gaining_coins(
    inventory: &Inventory,
    (coin, count): (Denomination, u64),
    why: &str,
    capacity: Weight,
) -> Result<(Inventory, Vec<InventoryApplied>, Weight), InventoryError> {
    let (standard, name) = standard_coin(coin);
    let held = inventory.items.iter().find(|item| item.coin == Some(coin));
    let id = held.map_or(standard, |item| item.id.as_str()).to_owned();
    if held.is_none() && inventory.item(&id).is_some() {
        return Err(InventoryError::CoinMismatch {
            owner: inventory.owner.clone(),
            item: id,
        });
    }
    let add = InventoryChange::Add {
        item: id.clone(),
        count,
        name: Some(name.to_owned()),
        look: Some(format!("{name}, {}.", why.trim())),
        usage: Some(ItemUse::Consumed),
        price_cp: None,
        why: why.to_owned(),
    };
    let (mut gained, applied) = apply_changes(inventory, &[add])?;
    if let Some(item) = gained.items.iter_mut().find(|item| item.id == id) {
        item.coin = Some(coin);
    }
    let weight = check_load(inventory, &gained, capacity)?;
    Ok((gained, applied, weight))
}
