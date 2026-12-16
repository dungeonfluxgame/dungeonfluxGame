//! The standard inventory of the dev host: what any owner holds, as items with a count, for any
//! number of owners. An owner is a character (player or NPC), a party's stash, a container or a
//! shop, told apart by its [`OwnerKind`] and nothing else. The host keeps one inventory per owner
//! in the campaign's world document (`store`, `world::document`), which is checkpointed with the
//! table; it reads the last committed snapshot on every call and commits a change whole or not
//! at all.
//!
//! The contract is typed and keyed by an owner id (`df_content::world_bible::is_valid_id`, the id
//! grammar of the world bible; item ids use it too, so an item may name a bible item). An item is
//! `{id, name, look, count}`: a stable id, its name, how it looks (its reference sheet in words)
//! and a count, never negative. Every operation is one atomic batch of [`InventoryChange`]s for one
//! owner, or a transfer between two: all of it is taken, or none, and a refusal is a typed
//! [`InventoryError`] with a stable key, never a panic.
//!
//! The pure rules are [`apply_changes`] and [`transfer`]: they validate against the owner's
//! inventory and give the new inventories and what each change came to ([`InventoryApplied`]);
//! `store` writes them. A model's judgement of a spoken line comes in as [`InventoryDelta`]s (an
//! item and a signed change), which [`changes_of`] turns into the same changes, so the judged path
//! and the explicit one are one path with one validation.
//!
//! A gain needs a source. A judged line that gains something says where it came from in a closed
//! [`GainSource`], and code checks it: `exchange` (something of the owner's goes down in the same
//! line, listed in `paid_with` and found in the same batch as a decrease of at least that much),
//! `found` (a thing offered at the active place is named), `given` (another character present is
//! named) or `made` (crafted from inputs, listed in `made_from` and consumed in the same batch). A
//! gain with no valid source is refused (`unsourced_gain`), and so are the decreases tied to it, so
//! both sides of an exchange apply or neither. A judged line is whole: when any entry of it is
//! refused, for any reason, none of its changes apply (a use, a sale and a purchase are never
//! applied by halves), and the judge is asked again with the refusals.
//!
//! An item's `use` says how it behaves. `consumed` (the default) is used up by use; `kept` is a
//! tool or possession that using does not use up. Code enforces it: a `consume` of a kept item is
//! refused, and a kept item's count falls only through a `remove` (it wore out, broke, was lost or
//! was given away). A judged line says which in a closed [`InventoryReason`].
//!
//! Every item has a reference sheet in the media library, `item-<owner id>-<item id>.png`
//! ([`sheet_name`]), so every picture draws it the same; one that is missing is asked for when a
//! picture shows the item.
//!
//! Where this belongs later: `df_model::checkpoint::InventoryItem` (`item`, `owner`, `quantity`,
//! the rule source, origin and attunement) is the rules-owned record. The dev host keeps the same
//! owner and item ids, and `count` is its `quantity`; the source, origin and attunement are the
//! rules owner's to add when the engine takes this over.

#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod bag;
#[cfg(feature = "dev-surfaces")]
pub mod cli;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod cli;
mod deals;
mod host;
mod judge;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod operations;
pub mod request;
#[cfg(feature = "dev-surfaces")]
pub mod routes;
#[cfg(not(feature = "dev-surfaces"))]
pub(crate) mod routes;
mod rules;
#[cfg_attr(
    not(feature = "dev-surfaces"),
    allow(dead_code, unused_imports, reason = "dev-only")
)]
mod screen;
mod shop;
mod store;
mod types;

#[cfg(test)]
mod bag_tests;
#[cfg(all(test, feature = "dev-surfaces"))]
mod screen_tests;

pub use self::bag::{
    BagLine, BagView, Bought, CoinLine, ContainerLoad, ShareLoad, ShopView, StockLine,
    standard_coin_of,
};
pub(crate) use self::bag::{
    apply_narrative_delta, bag_view, bag_view_in, buy, capacity_of, coin_of, coins_in,
    counting_coin, exact_coins, gain_starting_coins, purse_cp, purse_of, receive, recorded_buy,
    shop_view, shop_view_in,
};
pub use self::deals::{
    CoinAmount, CoinPrice, DealRecord, DealState, OpenDeal, OpenDeals, TermsFacts, deal_miss,
    is_shop, prices_in_coin, settle_change_cp, settle_deal, settle_refusal, speaks_of_settled,
    stock_total_cp, terms_facts, unsettled_accept, without_deal, worth_cp,
};
pub use self::host::{
    InventoryMiss, inventory_of, judged_miss, lying_here, lying_items_here, take_judged_changes,
};
pub(crate) use self::host::{
    change_own, drop_own, inventory_in, plan_gold, recorded_change, writing,
};
#[cfg(test)]
pub(crate) use self::host::change_own_with_capacity;
pub use self::judge::{
    FOUND_TRINKET_CP, GATHERED_UNIT_CP, GainContext, Judged, change_of, entries_token, judge_deltas,
};
pub use self::request::InventoryError;
pub use self::rules::{apply_changes, exchange, transfer};
pub use self::screen::follow_judged;
pub(super) use self::shop::give_till;
pub use self::shop::{ShopStock, stock_shop};
pub(super) use self::types::check_owner;
pub(crate) use self::types::logged_id;
pub use self::types::{
    ChangeKind, GATHERED_UNCATALOGUED_MAX, GainSource, Inventory, InventoryApplied,
    InventoryChange, InventoryDelta, InventoryItem, InventoryReason, ItemCount, ItemUse,
    MAX_ATTUNEMENT_SLOTS, OwnerKind, SCHEMA, Stowed, sheet_name,
};
