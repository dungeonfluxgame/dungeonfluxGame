//! Weight, baggage space and buying (`planning/town-to-tomb.md` part C).
//!
//! An item weighs what the SRD catalog says one unit weighs (`df_rules::srd_equipment_prices`), a
//! coin 1/50 lb (SRD p.89); an item the catalog does not list has no known weight and is named as
//! unweighed. A container the owner holds (an item with a catalog capacity) holds the items stowed
//! in it (`Stowed`) within its capacity: a weight limit (backpack 30 lb, pouch 6 lb) or a list of
//! the only things it takes (a quiver's 20 arrows). A container with only a volume or a liquid
//! measure (a chest, a flask) holds no items here: the SRD gives items no volume to measure them
//! by. A container is never put in another.
//!
//! A purchase ([`purchase`], the async [`buy`]) is one exchange between the buyer and the shop
//! through `exchange`, the transfer an agreed deal settles with: the buyer's coins (the SRD
//! change rule, `Coins::pay`) for the goods and the shop's exact change. A pack arrives as its
//! contents (SRD pp.96-97), stowed in the pack's own container as far as they fit and carried
//! beside it otherwise. Other goods go into the buyer's containers that could hold them as far as
//! they have room, and the rest is carried as it is. The purchase is refused whole, with nothing
//! moved, when the shop does not sell it, the buyer's coins are short, the shop cannot make change
//! or the load would pass the buyer's carrying capacity (`over_capacity`, SRD p.178); a count or
//! weight past u64 is `overflow`, never zero. Each purchase or refusal is one `INVENTORY` line.

mod coins;
mod narrative;
mod trade;
mod views;
mod weight;

pub use self::coins::standard_coin_of;
pub(crate) use self::coins::{
    coin_of, coins_in, counting_coin, exact_coins, goods_and_coins, purse_cp, purse_of,
};
pub(super) use self::coins::{
    DealPaid, coins_cp, deal_transfers, gaining_coins, standard_coin_id, with_till,
};
pub(crate) use self::narrative::apply_narrative_delta;
pub use self::trade::Bought;
pub(crate) use self::trade::{buy, gain_starting_coins, receive, recorded_buy};
pub(super) use self::trade::{Paid, pay_coins, paying, purchase};
#[cfg(test)]
pub(super) use self::trade::{receiving, why_id};
pub use self::views::{
    BagLine, BagView, CoinLine, ContainerLoad, ShareLoad, ShopView, StockLine,
};
pub(crate) use self::views::{bag_view, bag_view_in, shop_view, shop_view_in};
#[cfg(test)]
pub(super) use self::views::{view_of_bag, view_of_shop};
pub(crate) use self::weight::capacity_of;
pub(super) use self::weight::{carried_pounds, check_load, settle_stowed};
