//! Multi-turn bargaining, open deal tracking, price/terms inspection, settlement, and gifts.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use df_rules::srd_equipment_prices::Weight;

use super::bag;
use super::host::inventory_of;
use super::operations;
use super::request::{self, InventoryError};
use super::routes::{record_changed, record_refused};
use super::store;
use super::types::{
    GainSource, Inventory, InventoryApplied, InventoryDelta, InventoryItem, InventoryReason,
    ItemCount, OwnerKind, logged_counts, logged_id,
};
use crate::state::AppState;
use crate::world::document::OperationKey;

/// Where a deal between a line's speaker and one other character stands after the line: proposed,
/// answered with other terms, agreed, turned down, or a gift given freely. Only an agreed deal and
/// a gift move anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DealState {
    Offer,
    Counter,
    Accept,
    Refuse,
    /// The line gives what `gives` names to the other person, asking nothing back (a present, an
    /// apology): it moves one way at once and is never an accept of open terms.
    Gift,
}

impl DealState {
    pub const ALL: [Self; 5] = [
        Self::Offer,
        Self::Counter,
        Self::Accept,
        Self::Refuse,
        Self::Gift,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Offer => "offer",
            Self::Counter => "counter",
            Self::Accept => "accept",
            Self::Refuse => "refuse",
            Self::Gift => "gift",
        }
    }
}

/// An amount of money as it was said: how many of which coin (SRD 5.2.1 p.89: cp, sp, ep, gp,
/// pp), whatever coins the payer holds. In a deal's terms it is the standard coin item of that coin
/// ([`CoinAmount::terms`]), paid from the payer's purse with change when it settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoinAmount {
    pub amount: u64,
    pub coin: df_rules::coins::Denomination,
}

impl CoinAmount {
    /// The amount as an entry of a deal's terms: `amount` of the coin's standard coin item.
    pub fn terms(self) -> ItemCount {
        ItemCount {
            item: bag::standard_coin_id(self.coin).to_owned(),
            count: self.amount,
        }
    }
}

/// A model's word on the deal a line makes with `with` (an id of the characters present): where
/// it stands, what the speaker hands over (`gives`, from their own inventory) and what they receive
/// (`gets`, from `with`'s). Coins in the terms are any coin item, held or standard
/// (`copper-piece`): they are worth their coin and paid from the purse with change, never needed
/// in the coin named. Code checks the ids, counts and the purse when it settles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DealRecord {
    pub with: String,
    pub state: DealState,
    pub gives: Vec<ItemCount>,
    pub gets: Vec<ItemCount>,
}

/// `deltas` split into what stands and what passes between owners, which moves only by a deal
/// both sides agree to ([`settle_deal`]), never by one line: a sale, a gain by exchange, a gift
/// given to someone or received from someone. Using up, making, finding, losing or breaking
/// always stands. The entries taken out are answered as `item:reason` for the log.
pub fn without_deal(deltas: Vec<InventoryDelta>) -> (Vec<InventoryDelta>, Vec<String>) {
    // What a gain by exchange is paid with leaves by the trade, whatever reason its loss gives.
    let paid: Vec<String> = deltas
        .iter()
        .filter(|delta| delta.source == Some(GainSource::Exchange))
        .flat_map(|delta| delta.paid_with.iter().map(|named| named.item.clone()))
        .collect();
    let (dealt, kept): (Vec<InventoryDelta>, Vec<InventoryDelta>) =
        deltas.into_iter().partition(|delta| {
            (delta.change < 0 && paid.contains(&delta.item))
                || delta.reason == Some(InventoryReason::Sold)
                || delta.reason == Some(InventoryReason::GivenAway)
                || delta.source == Some(GainSource::Exchange)
                || delta.source == Some(GainSource::Given)
                || delta.to.is_some()
                || delta.giver.is_some()
        });
    let dealt = dealt
        .iter()
        .map(|delta| {
            let reason = match (delta.reason, delta.source) {
                (Some(reason), _) => reason.key(),
                (None, Some(source)) => source.key(),
                (None, None) => "-",
            };
            format!("{}:{reason}", logged_id(&delta.item))
        })
        .collect();
    (kept, dealt)
}

/// The terms open between two characters: what `proposer` gives and gets as they last put them
/// (an offer or a counter-offer), until a line accepts or turns them down or the party leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDeal {
    /// Names this offer to the world: settling it is one operation, so a settlement whose answer
    /// was lost is answered from its receipt when it is accepted again, never made twice.
    pub id: String,
    pub proposer: String,
    pub other: String,
    pub gives: Vec<ItemCount>,
    pub gets: Vec<ItemCount>,
}

impl OpenDeal {
    /// The terms as `owner`, one side of them, sees them: what they give and what they get.
    pub fn terms_of(&self, owner: &str) -> (&[ItemCount], &[ItemCount]) {
        if owner == self.proposer {
            (&self.gives, &self.gets)
        } else {
            (&self.gets, &self.gives)
        }
    }

    fn other_side(&self, owner: &str) -> &str {
        if owner == self.proposer {
            &self.other
        } else {
            &self.proposer
        }
    }
}

/// The deals open now, one for each pair of characters, and the last one each pair settled, kept
/// while the host runs; and the carrying capacity of each hero who may trade, as last weighed
/// ([`OpenDeals::weigh`]) for a deal's settling and its facts.
#[derive(Debug, Default)]
pub struct OpenDeals {
    open: Mutex<BTreeMap<(String, String), OpenDeal>>,
    settled: Mutex<BTreeMap<(String, String), OpenDeal>>,
    carrying: Mutex<BTreeMap<String, Weight>>,
    /// The things searched to a find, by place and thing id, kept while the host runs (a run's
    /// places have their own ids): each yields one find.
    searched: Mutex<BTreeSet<(String, String)>>,
}

/// What `qty` of `item` cost at `owner`'s stock price (the ware's `price_cp`, as
/// [`prices_in_coin`] tells it): none for a ware they do not hold priced, or a coin. A seller's
/// plain quote is this total; only a counter to open terms names another.
pub fn stock_total_cp(app: &AppState, owner: &str, item: &str, qty: u32) -> Option<u64> {
    inventory_of(app, owner)
        .iter()
        .find(|held| held.id == item && held.coin.is_none())?
        .price_cp?
        .checked_mul(u64::from(qty))
}

/// What one ware costs ([`prices_in_coin`]): the price in copper, and the same price exactly as an
/// amount of a coin, as the SRD's tables write it (`Price::quoted`) and as a deal names money.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoinPrice {
    pub item: String,
    pub price_cp: u64,
    pub price: CoinAmount,
}

/// What each priced ware of `inventory` costs, each in its own value (3 cp stays 3 cp, never a
/// gold piece rounded up); none when it prices nothing. A coin is no ware.
pub fn prices_in_coin(inventory: &[InventoryItem]) -> Vec<CoinPrice> {
    inventory
        .iter()
        .filter(|item| item.coin.is_none())
        .filter_map(|item| {
            let price_cp = item.price_cp?;
            let (amount, coin) = df_rules::coins::Price::from_copper(price_cp).quoted();
            Some(CoinPrice {
                item: item.id.clone(),
                price_cp,
                price: CoinAmount { amount, coin },
            })
        })
        .collect()
}

/// The key of the pair `a` and `b`, the same whichever speaks.
fn pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn deals_for_owner(map: &BTreeMap<(String, String), OpenDeal>, owner: &str) -> Vec<OpenDeal> {
    map.values()
        .filter(|deal| deal.proposer == owner || deal.other == owner)
        .cloned()
        .collect()
}

impl OpenDeals {
    fn open(&self) -> MutexGuard<'_, BTreeMap<(String, String), OpenDeal>> {
        lock_unpoisoned(&self.open)
    }

    /// The terms open between `a` and `b`.
    pub fn between(&self, a: &str, b: &str) -> Option<OpenDeal> {
        self.open().get(&pair(a, b)).cloned()
    }

    /// Every deal `owner` is one side of, with the other side.
    pub fn of(&self, owner: &str) -> Vec<OpenDeal> {
        deals_for_owner(&self.open(), owner)
    }

    fn put(&self, deal: OpenDeal) {
        self.open().insert(pair(&deal.proposer, &deal.other), deal);
    }

    fn settled(&self) -> MutexGuard<'_, BTreeMap<(String, String), OpenDeal>> {
        lock_unpoisoned(&self.settled)
    }

    /// The deals `owner` settled last with each other side.
    pub fn settled_of(&self, owner: &str) -> Vec<OpenDeal> {
        deals_for_owner(&self.settled(), owner)
    }

    fn take(&self, a: &str, b: &str) -> Option<OpenDeal> {
        self.open().remove(&pair(a, b))
    }

    fn carrying(&self) -> MutexGuard<'_, BTreeMap<String, Weight>> {
        lock_unpoisoned(&self.carrying)
    }

    /// Reads the carrying capacity of each of `owners` from their hero sheet (Strength and size,
    /// SRD p.178), as a purchase does, for the deals they may settle: an owner with no sheet or
    /// admitted size (a resident) has none, and a deal loads them without a limit. A line that may
    /// trade weighs its speaker and the others present before its facts are made.
    pub async fn weigh(&self, app: &AppState, owners: &[String]) {
        for owner in owners {
            match bag::capacity_of(app, owner).await {
                Ok(capacity) => self.carrying().insert(owner.clone(), capacity),
                Err(_) => self.carrying().remove(owner),
            };
        }
    }

    fn searched(&self) -> MutexGuard<'_, BTreeSet<(String, String)>> {
        lock_unpoisoned(&self.searched)
    }

    /// The things of `place` already searched to a find.
    pub(super) fn searched_at(&self, place: &str) -> Vec<String> {
        self.searched()
            .iter()
            .filter(|(at, _)| at == place)
            .map(|(_, thing)| thing.clone())
            .collect()
    }

    /// Marks `thing` of `place` searched to a find.
    pub(super) fn mark_searched(&self, place: &str, thing: &str) {
        self.searched().insert((place.to_owned(), thing.to_owned()));
    }

    /// The carrying capacity of `owner` as last weighed, if they have one.
    fn capacity(&self, owner: &str) -> Option<Weight> {
        self.carrying().get(owner).copied()
    }

    /// Returns the cached carrying capacity of `owner`, computing it on demand from the hero's
    /// derived creation sheet when the in-memory cache is cold (e.g. after restart) so
    /// `check_load` is never silently skipped.
    pub(super) fn capacity_or_compute(&self, app: &AppState, owner: &str) -> Option<Weight> {
        if let Some(cached) = self.capacity(owner) {
            return Some(cached);
        }
        if !owner.starts_with("hero-") {
            return None;
        }
        let path = app.players_dir().join("creation.json");
        let bytes = std::fs::read(path).ok()?;
        let table: df_table::creation::CreationTable = serde_json::from_slice(&bytes).ok()?;
        let capacity = table.builds().find_map(|creation| {
            let hero = creation.hero.as_ref()?;
            if crate::creation::rules::sheet_id(hero.hero) != owner {
                return None;
            }
            let sheet = crate::creation::HeroRules::sheet(hero, &creation.draft).ok()?;
            let size = sheet
                .size
                .and_then(df_rules::local_journey::SpeciesSize::from_key)?;
            Some(df_rules::srd_equipment_prices::carrying_capacity(
                sheet.ability_scores.strength,
                size,
            ))
        })?;
        self.carrying().insert(owner.to_owned(), capacity);
        Some(capacity)
    }

    /// Drops every open deal: the party left the place (`WORLD deal_dropped .. reason=left`).
    pub fn leave(&self, app: &AppState) {
        self.settled().clear();
        let dropped = std::mem::take(&mut *self.open());
        for deal in dropped.values() {
            app.record_line(format!(
                "WORLD deal_dropped owner={} with={} reason=left",
                logged_id(&deal.proposer),
                logged_id(&deal.other)
            ));
        }
    }
}

fn deal_side<'a>(
    app: &AppState,
    owner: &'a str,
    gives: &'a [ItemCount],
) -> operations::DealSide<'a> {
    operations::DealSide {
        owner,
        gives,
        capacity: app.deals().capacity_or_compute(app, owner),
    }
}

/// Why the side `owner` of a deal cannot hand over `items`: an item named twice or a count of none;
/// goods they hold none of or fewer than named; coins worth more than their purse (a coin is paid
/// from the whole purse with change, so it need not be held in the coin named). None when they
/// can.
fn side_miss(app: &AppState, owner: &str, items: &[ItemCount], field: &str) -> Option<String> {
    let held = inventory_of(app, owner);
    for (index, named) in items.iter().enumerate() {
        let holds = held
            .iter()
            .find(|item| item.id == named.item)
            .map_or(0, |item| item.count);
        let twice = items[..index]
            .iter()
            .any(|before| before.item == named.item);
        let coin = bag::coin_of(&held, &named.item).is_some();
        if named.count == 0 || (!coin && named.count > holds) || twice {
            return Some(format!(
                "deal.{field} names {}*{}, and {} holds {holds} of it",
                logged_id(&named.item),
                named.count,
                logged_id(owner)
            ));
        }
    }
    let short = |coins_cp: u64| {
        format!(
            "deal.{field} names coins worth {coins_cp} cp, and {} holds coins worth {} cp",
            logged_id(owner),
            bag::purse_cp(owner, &held).unwrap_or(u64::MAX)
        )
    };
    match bag::goods_and_coins(owner, &held, items) {
        Ok((_, coins_cp)) if bag::purse_cp(owner, &held).is_ok_and(|purse| coins_cp <= purse) => {
            None
        }
        Ok((_, coins_cp)) => Some(short(coins_cp)),
        Err(_) => Some(short(u64::MAX)),
    }
}

/// What `items` of `owner` are worth in copper: the wares at their prices, and the coins at their
/// coins' value (a coin they do not hold at its standard coin's, `bag::coin_of`). An item that is
/// neither priced nor money counts in neither.
pub fn worth_cp(app: &AppState, owner: &str, items: &[ItemCount]) -> (u64, u64) {
    let held = inventory_of(app, owner);
    worth_of(owner, &held, items)
}

/// [`worth_cp`] of `items` of `owner`, who holds `held`.
fn worth_of(owner: &str, held: &[InventoryItem], items: &[ItemCount]) -> (u64, u64) {
    let found = |named: &ItemCount| held.iter().find(|item| item.id == named.item);
    let wares = items.iter().fold(0_u64, |wares, named| match found(named) {
        Some(InventoryItem {
            coin: None,
            price_cp: Some(price),
            ..
        }) => wares.saturating_add(named.count.saturating_mul(*price)),
        _ => wares,
    });
    // A purse past u64 is worth the most a count can say.
    let coins = bag::goods_and_coins(owner, held, items).map_or(u64::MAX, |(_, coins_cp)| coins_cp);
    (wares, coins)
}

/// One side of terms as a line's facts show it ([`terms_facts`]): the goods by id and count, the
/// coins as they were named (an amount of a coin, `CoinAmount`), and what each is worth in copper
/// (`wares_cp` at the wares' prices, `coins_cp` at the coins' value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TermsFacts {
    pub goods: Vec<ItemCount>,
    pub coins: Vec<CoinAmount>,
    pub wares_cp: u64,
    pub coins_cp: u64,
}

/// `items`, one side of terms that `owner` hands over, as a line's facts show it: goods apart from
/// coins, each coin as the amount and coin it names, whatever coins the purse holds.
pub fn terms_facts(app: &AppState, owner: &str, items: &[ItemCount]) -> TermsFacts {
    let held = inventory_of(app, owner);
    let (wares_cp, coins_cp) = worth_of(owner, &held, items);
    let mut goods = Vec::new();
    let mut coins = Vec::new();
    for named in items {
        match bag::coin_of(&held, &named.item) {
            Some(coin) => coins.push(CoinAmount {
                amount: named.count,
                coin,
            }),
            None => goods.push(named.clone()),
        }
    }
    TermsFacts {
        goods,
        coins,
        wares_cp,
        coins_cp,
    }
}

/// Why the terms `open` would be refused if they were accepted now (the typed refusal's key:
/// `insufficient_coin`, `no_change`, `insufficient`, `over_capacity` for a hero weighed by
/// [`OpenDeals::weigh`], ...), worked out on both sides' inventories
/// with nothing written; none when they would settle. A line's facts carry it, so no line says a
/// trade went through that the books would refuse.
pub fn settle_refusal(app: &AppState, open: &OpenDeal) -> Option<&'static str> {
    settle_preview(app, open).err().map(|error| error.key())
}

/// The change in copper the payee would hand back if the terms `open` were accepted now (none when
/// no coins would move, or the books would refuse them), worked out with nothing written: the one
/// figure a line may say for the change (`{change}`), never the speaker's own arithmetic.
pub fn settle_change_cp(app: &AppState, open: &OpenDeal) -> Option<u64> {
    settle_preview(app, open)
        .ok()
        .flatten()
        .map(|paid| paid.change_cp)
}

/// What settling the terms `open` would come to now, on both sides' inventories with nothing
/// written: the payment, when coins would move, or the typed refusal.
fn settle_preview(
    app: &AppState,
    open: &OpenDeal,
) -> Result<Option<bag::DealPaid>, InventoryError> {
    let book = store::inventory_book(app);
    let proposer = store::read_inventory(&book, &open.proposer)?;
    let other = store::read_inventory(&book, &open.other)?;
    if let Some(unpaid) = unpaid_wares((&proposer, &open.gives), (&other, &open.gets)) {
        return Err(unpaid);
    }
    operations::settled(
        (&proposer, deal_side(app, &open.proposer, &open.gives)),
        (&other, deal_side(app, &open.other, &open.gets)),
        "terms",
    )
    .map(|(_, _, _, paid)| paid)
}

/// Whether two terms between `owner` and `other` are the same deal: the same goods and counts each
/// way, in any order, and coins of the same worth each way, whatever coin they are named in (six
/// copper pieces are the open six copper, however the purse will pay them). With `Money::Ignored`
/// only the goods are compared, and a side that names no goods keeps the open terms' own: an
/// accept's money is never its terms (it may name the coin handed to pay, or the change it gives
/// back), so the open price stands and the change is the books'.
fn same_deal(
    app: &AppState,
    (owner, other): (&str, &str),
    (gives, gets): (&[ItemCount], &[ItemCount]),
    (named_gives, named_gets): (&[ItemCount], &[ItemCount]),
    money: Money,
) -> bool {
    let side = |side_owner: &str, open: &[ItemCount], named: &[ItemCount]| {
        let held = inventory_of(app, side_owner);
        match (
            bag::goods_and_coins(side_owner, &held, open),
            bag::goods_and_coins(side_owner, &held, named),
        ) {
            // An accept that names no goods on a side (it speaks only of the coin handed or the
            // change) leaves that side's goods as the open terms have them.
            (Ok((open_goods, open_cp)), Ok((named_goods, named_cp))) => match money {
                Money::Compared => named_cp == open_cp && same_terms(&open_goods, &named_goods),
                Money::Ignored => named_goods.is_empty() || same_terms(&open_goods, &named_goods),
            },
            _ => false,
        }
    };
    side(owner, gives, named_gives) && side(other, gets, named_gets)
}

/// Whether [`same_deal`] compares the money of two terms or only their goods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Money {
    Compared,
    Ignored,
}

/// Whether two lists of terms name the same items and counts, in any order.
fn same_terms(left: &[ItemCount], right: &[ItemCount]) -> bool {
    let sorted = |items: &[ItemCount]| {
        let mut pairs: Vec<(String, u64)> = items
            .iter()
            .map(|named| (named.item.clone(), named.count))
            .collect();
        pairs.sort();
        pairs
    };
    sorted(left) == sorted(right)
}

/// Why an owner cannot trade away `items`: uncatalogued gathered items are non-sellable, and a
/// shop's ware is sold only at its price.
fn unpriced_miss(app: &AppState, owner: &str, items: &[ItemCount]) -> Option<String> {
    let book = store::inventory_book(app);
    let held = store::read_inventory(&book, owner).ok()?;
    if let Some(named) = items
        .iter()
        .find(|named| held.non_sellable.contains(&named.item))
    {
        return Some(format!(
            "{} is a gathered item and cannot be sold",
            logged_id(&named.item)
        ));
    }
    if held.kind != OwnerKind::Shop {
        return None;
    }
    items
        .iter()
        .find(|named| {
            held.item(&named.item)
                .is_some_and(|item| item.price_cp.is_none() && item.coin.is_none())
        })
        .map(|named| {
            format!(
                "{} has no price for {}, so it is not for sale",
                logged_id(owner),
                logged_id(&named.item)
            )
        })
}

/// Why the deal a line of `owner` makes cannot stand, in words the judge is asked again with: the
/// other side is not someone present; an offer or counter-offer names nothing, or names what its
/// side does not hold (`gives` from `owner`'s holdings, `gets` from the other side's); an accept or
/// a refusal has no open terms to answer. None when it stands.
pub fn deal_miss(
    app: &AppState,
    owner: &str,
    deal: &DealRecord,
    present: &[String],
) -> Option<String> {
    let with = logged_id(&deal.with);
    if !present.contains(&deal.with) {
        return Some(format!("deal.with {with} is not someone present"));
    }
    match deal.state {
        DealState::Accept => match app.deals().between(owner, &deal.with) {
            None => Some(format!("there are no open terms with {with} to accept")),
            // Terms stand when the other side agrees to them, never by their own proposer.
            Some(open) if open.proposer == owner => Some(format!(
                "the open terms are this character's own: only {with} can accept them"
            )),
            Some(_) => None,
        },
        DealState::Refuse => app
            .deals()
            .between(owner, &deal.with)
            .is_none()
            .then(|| format!("there are no open terms with {with} to refuse")),
        DealState::Gift => {
            if deal.gives.is_empty() || !deal.gets.is_empty() {
                return Some(
                    "a gift names what is given in gives and asks nothing back: gets is empty"
                        .to_owned(),
                );
            }
            side_miss(app, owner, &deal.gives, "gives")
        }
        DealState::Offer | DealState::Counter => {
            if deal.gives.is_empty() && deal.gets.is_empty() {
                return Some("an offer or counter-offer names what changes hands".to_owned());
            }
            if deal.state == DealState::Counter && turned_around(app, owner, deal) {
                return Some(format!(
                    "the counter turns the open terms with {with} around: what each side hands \
                     over stays on its side (the one giving the goods still gives them, the one \
                     paying still pays)"
                ));
            }
            // Terms just settled are done: thanks or a hand-over of them is no new deal.
            let resettled = app.deals().settled_of(owner).iter().any(|settled| {
                settled.other_side(owner) == deal.with
                    && same_deal(
                        app,
                        (owner, &deal.with),
                        settled.terms_of(owner),
                        (&deal.gives, &deal.gets),
                        Money::Compared,
                    )
            });
            if resettled {
                return Some(format!(
                    "these terms were just settled with {with}: a new deal needs new terms"
                ));
            }
            side_miss(app, owner, &deal.gives, "gives")
                .or_else(|| side_miss(app, &deal.with, &deal.gets, "gets"))
                .or_else(|| unpriced_miss(app, owner, &deal.gives))
                .or_else(|| unpriced_miss(app, &deal.with, &deal.gets))
        }
    }
}

/// Whether the counter `deal` of `owner` turns the open terms around: goods the open terms have one
/// side hand over named on the other side, or the money flowing the other way. A counter changes
/// what is given, never who gives it.
fn turned_around(app: &AppState, owner: &str, deal: &DealRecord) -> bool {
    let Some(open) = app.deals().between(owner, &deal.with) else {
        return false;
    };
    let (gives, gets) = open.terms_of(owner);
    let own = inventory_of(app, owner);
    let theirs = inventory_of(app, &deal.with);
    let split = |owner: &str, held: &[InventoryItem], items: &[ItemCount]| {
        bag::goods_and_coins(owner, held, items).unwrap_or_default()
    };
    let (open_gives, open_paid) = split(owner, &own, gives);
    let (open_gets, open_received) = split(&deal.with, &theirs, gets);
    let (named_gives, named_paid) = split(owner, &own, &deal.gives);
    let (named_gets, named_received) = split(&deal.with, &theirs, &deal.gets);
    let crossed = |left: &[ItemCount], right: &[ItemCount]| {
        left.iter()
            .any(|named| right.iter().any(|other| other.item == named.item))
    };
    let goods = crossed(&open_gives, &named_gets) || crossed(&open_gets, &named_gives);
    let open_flow = open_paid.cmp(&open_received);
    let named_flow = named_paid.cmp(&named_received);
    let money = open_flow != std::cmp::Ordering::Equal
        && named_flow != std::cmp::Ordering::Equal
        && open_flow != named_flow;
    goods || money
}

/// Whether the accept `deal` of `owner` names other goods than the open terms: it does not settle
/// them and is a counter at what it names. The money an accept names is never its terms (the coin
/// handed to pay, or change given back: Jev reads an accept at another price as a counter), so the
/// open price stands; an accept that names nothing takes the open terms as they stand.
fn accept_differs(app: &AppState, owner: &str, deal: &DealRecord) -> bool {
    let own = inventory_of(app, owner);
    let theirs = inventory_of(app, &deal.with);
    let has_goods = |who: &str, held: &[InventoryItem], items: &[ItemCount]| {
        bag::goods_and_coins(who, held, items)
            .map(|(goods, _)| !goods.is_empty())
            .unwrap_or(!items.is_empty())
    };
    let named_goods =
        has_goods(owner, &own, &deal.gives) || has_goods(&deal.with, &theirs, &deal.gets);
    app.deals().between(owner, &deal.with).is_some_and(|open| {
        named_goods
            && !same_deal(
                app,
                (owner, &deal.with),
                open.terms_of(owner),
                (&deal.gives, &deal.gets),
                Money::Ignored,
            )
    })
}

/// Whether `owner` keeps a shop (a keeper whose wares have prices), from their stored inventory.
pub fn is_shop(app: &AppState, owner: &str) -> bool {
    store::read_inventory(&store::inventory_book(app), owner)
        .is_ok_and(|inventory| inventory.kind == OwnerKind::Shop)
}

/// Whether a line of `owner` that says goods or coins change hands, yet settles nothing itself,
/// can only be speaking of a trade the books already recorded: no terms are open between `owner`
/// and anyone `present`, and terms with one of them were settled (a hand-over or thanks after the
/// sale). Otherwise the exchange it claims is not recorded.
pub fn speaks_of_settled(app: &AppState, owner: &str, present: &[String]) -> bool {
    let with_present = |deal: &OpenDeal| present.iter().any(|id| *id == deal.other_side(owner));
    let deals = app.deals();
    !deals.of(owner).iter().any(with_present) && deals.settled_of(owner).iter().any(with_present)
}

/// Why the accept `deal` of `owner` would not settle anything, as a key with no ids or names in it
/// (it reaches the speaker's own words): `does_not_stand` ([`deal_miss`]), `other_terms` (it
/// names other terms than the open ones: a counter, which moves nothing), or the typed refusal's
/// key when the books refuse the open terms ([`settle_refusal`]: `insufficient_coin`,
/// `no_change`, `over_capacity`, ...). None when it would settle, and for every other state.
pub fn unsettled_accept(
    app: &AppState,
    owner: &str,
    deal: &DealRecord,
    present: &[String],
) -> Option<&'static str> {
    if deal.state != DealState::Accept {
        return None;
    }
    if deal_miss(app, owner, deal, present).is_some() {
        return Some("does_not_stand");
    }
    if accept_differs(app, owner, deal) {
        return Some("other_terms");
    }
    settle_refusal(app, &app.deals().between(owner, &deal.with)?)
}

/// The offer `deal` of `owner`, a buyer, at the price the shop it buys from asks, when it pays
/// only money for goods all priced in that shop's stock and names more than that price ("one
/// ration, here's a gold piece" for a 5 sp ration): the coin named is what is handed, not the
/// price, so the terms are the price ([`stock_total_cp`], as `Price::quoted` says it) and the
/// change comes back when they settle. Only the side paying coin to a shop is repriced: a shop's
/// own offer is never turned into a payment of its own. Answers the offer at that price, the copper
/// named and the price; none otherwise (an offer at or under the price stands as it was put).
fn tendered_offer(
    app: &AppState,
    owner: &str,
    deal: &DealRecord,
) -> Option<(DealRecord, u64, u64)> {
    if !is_shop(app, &deal.with) || is_shop(app, owner) {
        return None;
    }
    let held = inventory_of(app, owner);
    let (goods_given, named_cp) = bag::goods_and_coins(owner, &held, &deal.gives).ok()?;
    if !goods_given.is_empty() || deal.gets.is_empty() {
        return None;
    }
    let price_cp = deal.gets.iter().try_fold(0_u64, |total, named| {
        let qty = u32::try_from(named.count).ok()?;
        total.checked_add(stock_total_cp(app, &deal.with, &named.item, qty)?)
    })?;
    if price_cp == 0 || named_cp <= price_cp {
        return None;
    }
    let (amount, coin) = df_rules::coins::Price::from_copper(price_cp).quoted();
    let priced = DealRecord {
        gives: vec![CoinAmount { amount, coin }.terms()],
        ..deal.clone()
    };
    Some((priced, named_cp, price_cp))
}

/// Takes the deal a line of `owner` makes (checked by [`deal_miss`]; a deal that does not stand is
/// one `WORLD deal_invalid` line and changes nothing). An offer or a counter-offer opens its terms
/// between the two, replacing any open ones (`WORLD deal_open`); a refusal drops them (`WORLD
/// deal_dropped .. reason=refused`); an accept of the open terms (or of terms of the same worth,
/// [`same_deal`]; other terms are a counter, `WORLD deal_accept_differs`) settles them as one
/// atomic transaction between the two owners through [`super::transfer`], the coins paid from the
/// payer's purse with change (`WORLD deal_settled`, each change one `WORLD inventory_changed`
/// line, then one `INVENTORY deal` line; a transaction refused is `WORLD refused
/// verb=inventory_deal` and drops the terms). Answers the changes taken.
pub fn settle_deal(
    app: &AppState,
    owner: &str,
    deal: &DealRecord,
    present: &[String],
) -> Vec<InventoryApplied> {
    let with = logged_id(&deal.with);
    if deal_miss(app, owner, deal, present).is_some() {
        app.record_line(format!(
            "WORLD deal_invalid owner={owner} with={with} state={}",
            deal.state.key()
        ));
        return Vec::new();
    }
    match deal.state {
        DealState::Offer | DealState::Counter => {
            let tendered = (deal.state == DealState::Offer)
                .then(|| tendered_offer(app, owner, deal))
                .flatten();
            let deal = match &tendered {
                Some((priced, named_cp, price_cp)) => {
                    app.record_line(format!(
                        "WORLD deal_tendered owner={owner} with={with} named_cp={named_cp} \
                         price_cp={price_cp}"
                    ));
                    priced
                }
                None => deal,
            };
            app.record_line(format!(
                "WORLD deal_open state={} owner={owner} with={with} gives={} gets={}",
                deal.state.key(),
                logged_counts(&deal.gives),
                logged_counts(&deal.gets)
            ));
            app.deals().put(OpenDeal {
                id: mint_deal_id(),
                proposer: owner.to_owned(),
                other: deal.with.clone(),
                gives: deal.gives.clone(),
                gets: deal.gets.clone(),
            });
            Vec::new()
        }
        DealState::Refuse => {
            app.deals().take(owner, &deal.with);
            app.record_line(format!(
                "WORLD deal_dropped owner={owner} with={with} reason=refused"
            ));
            Vec::new()
        }
        DealState::Gift => give(app, owner, deal),
        DealState::Accept => {
            if accept_differs(app, owner, deal) {
                let counter = DealRecord {
                    state: DealState::Counter,
                    ..deal.clone()
                };
                app.record_line(format!(
                    "WORLD deal_accept_differs owner={owner} with={with}: taken as a counter"
                ));
                return settle_deal(app, owner, &counter, present);
            }
            // The offer stays open until the settlement is committed: a save that did not happen
            // (busy, not committed, withheld) leaves it where it was, to be accepted again.
            let Some(open) = app.deals().between(owner, &deal.with) else {
                return Vec::new();
            };
            let book = store::inventory_book(app);
            let why = format!("deal between {} and {}", open.proposer, open.other);
            // The terms are worked out first (`settle_preview`: a shop's wares never for nothing),
            // then written in one transaction.
            let operation = OperationKey::new(
                &format!("deal-{}", open.id),
                "deal",
                &(&open.proposer, &open.other),
                &(&open.gives, &open.gets),
            )
            .map(|key| match deal_order(&open.id) {
                Some(order) => key.ordered(order),
                None => key,
            })
            .map_err(|_| InventoryError::InvalidOperation);
            let settled = operation.and_then(|operation| {
                // A settlement the world already holds is answered from its receipt, not
                // previewed against stock that has moved since.
                if let Some(done) =
                    store::recorded::<(request::Changed, Option<bag::DealPaid>)>(&book, &operation)?
                {
                    return Ok((done, true));
                }
                settle_preview(app, &open)?;
                let once = operations::settle(
                    &book,
                    Some(&operation),
                    (
                        deal_side(app, &open.proposer, &open.gives),
                        deal_side(app, &open.other, &open.gets),
                    ),
                    &why,
                )?;
                Ok((once.value, once.replayed))
            });
            // Only a committed trade consumes the offer: whatever kept the change from being saved
            // (busy, not committed, withheld, a stale plan, a checkpoint the store refused or that
            // was too large) leaves it open, and accepting again plans afresh.
            let retryable = matches!(&settled, Err(InventoryError::NotSaved { .. }));
            if retryable {
                if let Err(error) = &settled {
                    record_refused(app, "deal", error);
                }
                app.record_line(format!(
                    "WORLD deal_kept owner={owner} with={with} reason=not_saved"
                ));
                return Vec::new();
            }
            app.deals().take(owner, &deal.with);
            let (gives, gets) = open.terms_of(owner);
            // What the wares cost and what the coins are worth, each side's, before they moved.
            let (gives_wares, gives_coins) = worth_cp(app, owner, gives);
            let (gets_wares, gets_coins) = worth_cp(app, open.other_side(owner), gets);
            match settled {
                Ok(((changed, paid), replayed)) => {
                    app.record_line(format!(
                        "WORLD deal_settled owner={owner} with={} gives={} gets={} \
                         wares_cp={} coins_cp={}",
                        logged_id(open.other_side(owner)),
                        logged_counts(gives),
                        logged_counts(gets),
                        gives_wares + gets_wares,
                        gives_coins.saturating_add(gets_coins)
                    ));
                    // A settlement answered from its receipt was recorded when it was made.
                    if !replayed {
                        record_changed(app, &changed);
                        record_deal_paid(app, &changed, paid.as_ref());
                    }
                    app.deals()
                        .settled()
                        .insert(pair(&open.proposer, &open.other), open.clone());
                    changed.applied
                }
                Err(error) => {
                    record_refused(app, "deal", &error);
                    app.record_line(format!(
                        "WORLD deal_dropped owner={owner} with={with} reason={}",
                        error.key()
                    ));
                    Vec::new()
                }
            }
        }
    }
}

/// A new offer's id: the time it was made (milliseconds since the epoch) and random bits, so the
/// world can tell its settlement is older than anything it forgot.
fn mint_deal_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    format!("{now}-{:032x}", crate::engine::fresh_id::random_u128())
}

/// The time an offer's id carries, when it has one.
fn deal_order(id: &str) -> Option<u64> {
    id.split_once('-')?.0.parse().ok()
}

/// Why terms between `a` and `b` (each with what it gives) would hand a shop's priced wares over
/// for nothing: a side that is a shop gives wares of its own priced stock, and the other side gives
/// nothing at all. A shop sells its wares only for a price; a gift is its own state
/// ([`DealState::Gift`], given at once), never terms. `not_for_sale`, naming the ware.
fn unpaid_wares(
    (a, a_gives): (&Inventory, &[ItemCount]),
    (b, b_gives): (&Inventory, &[ItemCount]),
) -> Option<InventoryError> {
    [(a, a_gives, b_gives), (b, b_gives, a_gives)]
        .into_iter()
        .find_map(|(shop, gives, paid)| {
            if shop.kind != OwnerKind::Shop || !paid.is_empty() {
                return None;
            }
            gives
                .iter()
                .find(|named| {
                    shop.item(&named.item)
                        .is_some_and(InventoryItem::is_priced_ware)
                })
                .map(|named| InventoryError::NotForSale {
                    shop: shop.owner.clone(),
                    item: named.item.clone(),
                })
        })
}

/// The gift `deal` of `owner`, given at once: what `gives` names moves to `with` through the deal's
/// one transaction, and nothing comes back (`WORLD deal_gift owner= with= gives=`, each change one
/// `WORLD inventory_changed` line, then `INVENTORY deal`). Giving freely ends any bargaining
/// between the two: terms open between them are dropped (`WORLD deal_dropped .. reason=gift`), so
/// a stale offer is never settled by a later line. A refused gift is `WORLD refused
/// verb=inventory_deal` and moves nothing.
fn give(app: &AppState, owner: &str, deal: &DealRecord) -> Vec<InventoryApplied> {
    let with = logged_id(&deal.with);
    if app.deals().take(owner, &deal.with).is_some() {
        app.record_line(format!(
            "WORLD deal_dropped owner={owner} with={with} reason=gift"
        ));
    }
    let settled = operations::settle(
        &store::inventory_book(app),
        None,
        (
            deal_side(app, owner, &deal.gives),
            deal_side(app, &deal.with, &[]),
        ),
        &format!("gift from {owner} to {}", deal.with),
    )
    .map(|once| once.value);
    match settled {
        Ok((changed, paid)) => {
            app.record_line(format!(
                "WORLD deal_gift owner={owner} with={with} gives={}",
                logged_counts(&deal.gives)
            ));
            record_changed(app, &changed);
            record_deal_paid(app, &changed, paid.as_ref());
            changed.applied
        }
        Err(error) => {
            record_refused(app, "deal", &error);
            Vec::new()
        }
    }
}

/// The `INVENTORY deal owner= with= payer= cp= handed_cp= change_cp= coins_before= coins_after=
/// weight= with_weight=` line of a settled deal: its two sides (`changed.owners`, the proposer
/// first), who paid the coins' net worth in copper (`-` and zeros when none moved), the coins
/// handed and the change back, the payer's coins before and after, and what each side carries
/// after it, in pounds.
fn record_deal_paid(app: &AppState, changed: &request::Changed, paid: Option<&bag::DealPaid>) {
    let [first, second] = changed.owners.as_slice() else {
        return;
    };
    let weight = |view: &request::InventoryView| {
        bag::carried_pounds(&view.inventory).unwrap_or_else(|error| error.key().to_owned())
    };
    let (payer, cp, handed_cp, change_cp, before, after) = match paid {
        Some(paid) => {
            let after = changed
                .owners
                .iter()
                .find(|view| view.inventory.owner == paid.payer)
                .and_then(|view| bag::coins_cp(&view.inventory).ok())
                .unwrap_or(u64::MAX);
            (
                logged_id(&paid.payer),
                paid.cp,
                paid.handed_cp,
                paid.change_cp,
                paid.coins_before_cp,
                after,
            )
        }
        None => ("-", 0, 0, 0, 0, 0),
    };
    app.record_line(format!(
        "INVENTORY deal owner={} with={} payer={payer} cp={cp} handed_cp={handed_cp} \
         change_cp={change_cp} coins_before={before} coins_after={after} weight={} with_weight={}",
        logged_id(&first.inventory.owner),
        logged_id(&second.inventory.owner),
        weight(first),
        weight(second)
    ));
}
