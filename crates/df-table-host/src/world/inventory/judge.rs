//! Pure validation, sales repair, and atomic judgement of spoken-line [`InventoryDelta`] batches.

use std::collections::BTreeMap;

use super::bag;
use super::request::InventoryError;
use super::rules::apply_changes;
use super::types::{
    GATHERED_UNCATALOGUED_MAX, GainSource, Inventory, InventoryChange, InventoryDelta,
    InventoryReason, ItemCount, ItemUse, logged_counts, logged_id, nonblank,
};

/// The most one found item is worth, in copper: a trinket (SRD 5.2.1 p.89: 100 cp is 1 gp). A
/// place's thing records nothing it holds, so a search finds a small thing, never plate armour
/// to sell.
pub const FOUND_TRINKET_CP: u64 = 100;

/// The most one gathered item may be worth, in copper, when the catalog or the world prices it: a
/// copper (SRD 5.2.1 p.89). A gathered thing the catalog does not know is worth nothing (it has no
/// price, so no shop buys it).
pub const GATHERED_UNIT_CP: u64 = 1;

/// The most entries of a judged line written to the log.
const LOGGED_ENTRIES: usize = 40;

/// How many things one line finds at one thing of the place: a place's thing says no count of what
/// is there, so a search finds one thing at it, never a heap.
const FOUND_AT_A_THING: u64 = 1;

/// The change `delta` comes to: a gain is an add, being used up a consume, and any other loss a
/// remove; a change of zero is no change. The reason must fit the direction, and a loss must have
/// one.
pub fn change_of(delta: &InventoryDelta) -> Result<Option<InventoryChange>, InventoryError> {
    if delta.change == 0 {
        return Ok(None);
    }
    let (item, count, why) = (
        delta.item.clone(),
        delta.change.unsigned_abs(),
        delta.why.clone(),
    );
    let invalid = || InventoryError::InvalidReason {
        item: delta.item.clone(),
    };
    Ok(Some(match (delta.change > 0, delta.reason) {
        (true, None | Some(InventoryReason::Gained)) => InventoryChange::Add {
            name: delta.name.clone(),
            look: delta.look.clone(),
            usage: delta.usage,
            price_cp: None,
            item,
            count,
            why,
        },
        (true, Some(_)) | (false, Some(InventoryReason::Gained)) => return Err(invalid()),
        (false, None) => {
            return Err(InventoryError::UnreasonedLoss { item });
        }
        (false, Some(InventoryReason::UsedUp)) => InventoryChange::Consume { item, count, why },
        (false, Some(_)) => InventoryChange::Remove { item, count, why },
    }))
}

/// What a judged gain's source is checked against: the ids of the things offered at the place (for
/// `found`), the things of it already searched to a find (`searched`: a thing yields one find for
/// the run), the items the world file knows with their value in copper (`known`, its bible's
/// items) and the ids of the characters present (for `given`).
pub struct GainContext<'a> {
    pub things: &'a [String],
    /// What lies on the ground of the place (left there: thrown, dropped), which a hero picks back
    /// up as a find of that very item, whatever it is worth.
    pub lying: &'a [ItemCount],
    pub searched: &'a [String],
    pub known: &'a [(String, u64)],
    pub present: &'a [String],
}

/// Whether the found `delta` picks back up what lies on the place's ground: the thing it is found
/// at is the lying item itself, and no more of it than lies there.
fn picks_up_lying(context: &GainContext<'_>, delta: &InventoryDelta) -> bool {
    delta.source == Some(GainSource::Found)
        && delta.place_thing.as_deref() == Some(delta.item.as_str())
        && u64::try_from(delta.change).is_ok_and(|count| {
            context
                .lying
                .iter()
                .any(|lies| lies.item == delta.item && lies.count >= count)
        })
}

/// Whether a gathered gain of `item` is an uncatalogued item (neither in the SRD catalog nor
/// priced in the world bible).
pub(super) fn is_uncatalogued_item(item: &str, context: &GainContext<'_>) -> bool {
    let world = context.known.iter().any(|(known, _)| known == item);
    let catalogued = df_rules::srd_equipment_prices::equipment(item).is_some();
    !world && !catalogued
}

/// Unit copper value of `item` from the world bible, falling back to the SRD equipment catalog.
fn known_or_catalog_cp(context: &GainContext<'_>, item: &str) -> Option<u64> {
    context
        .known
        .iter()
        .find(|(known, _)| known == item)
        .map(|(_, value_cp)| *value_cp)
        .or_else(|| df_rules::srd_equipment_prices::price_cp(item).map(|price| price.copper()))
}

/// Checks whether a [`GainSource::Gathered`] gain stands: no coin, no named place thing,
/// catalog/world items worth at most [`GATHERED_UNIT_CP`] apiece and [`FOUND_TRINKET_CP`] total,
/// and uncatalogued items capped at [`GATHERED_UNCATALOGUED_MAX`] total held (non-sellable).
fn check_gatherable(
    inventory: &Inventory,
    delta: &InventoryDelta,
    context: &GainContext<'_>,
) -> Result<(), InventoryError> {
    let unsourced = || InventoryError::UnsourcedGain {
        item: delta.item.clone(),
    };
    if delta.place_thing.is_some() || bag::coin_of(&inventory.items, &delta.item).is_some() {
        return Err(unsourced());
    }
    let Ok(count) = u64::try_from(delta.change) else {
        return Err(unsourced());
    };
    let catalogued = df_rules::srd_equipment_prices::equipment(&delta.item).is_some();
    match known_or_catalog_cp(context, &delta.item) {
        Some(value_cp) => {
            if value_cp <= GATHERED_UNIT_CP
                && count
                    .checked_mul(value_cp)
                    .is_some_and(|total| total <= FOUND_TRINKET_CP)
            {
                Ok(())
            } else {
                Err(unsourced())
            }
        }
        // A catalog item with no whole-copper price is not gathered; an uncatalogued item is
        // capped at GATHERED_UNCATALOGUED_MAX total held and flagged non-sellable.
        None if catalogued => Err(unsourced()),
        None => {
            let held = inventory.item(&delta.item).map_or(0, |item| item.count);
            let total = held.saturating_add(count);
            if total > GATHERED_UNCATALOGUED_MAX {
                Err(InventoryError::GatheredLimitExceeded {
                    item: delta.item.clone(),
                    count: total,
                    limit: GATHERED_UNCATALOGUED_MAX,
                })
            } else {
                Ok(())
            }
        }
    }
}

/// The copper value of one unit of `item` for crafting validation: world bible value, SRD catalog
/// price, coin denomination value, or the held item's stored price (0 for uncatalogued items).
fn item_unit_value_cp(inventory: &Inventory, context: &GainContext<'_>, item: &str) -> u64 {
    if let Some(coin) = bag::coin_of(&inventory.items, item) {
        return coin.copper();
    }
    if let Some(value_cp) = known_or_catalog_cp(context, item) {
        return value_cp;
    }
    inventory
        .item(item)
        .and_then(|held| held.price_cp)
        .unwrap_or(0)
}

/// Total copper value of a list of crafting input materials.
pub(super) fn materials_value_cp(
    inventory: &Inventory,
    context: &GainContext<'_>,
    materials: &[ItemCount],
) -> u128 {
    materials.iter().fold(0_u128, |acc, material| {
        let unit = item_unit_value_cp(inventory, context, &material.item);
        acc.saturating_add(u128::from(unit).saturating_mul(u128::from(material.count)))
    })
}

/// Validates SRD 5.2.1 p. 97 crafting economics: crafted output value must not exceed 2x the total
/// copper value of the materials consumed in `delta.made_from`.
fn check_craft_value(
    inventory: &Inventory,
    delta: &InventoryDelta,
    count: u64,
    context: &GainContext<'_>,
) -> Result<(), InventoryError> {
    let output_unit_cp = item_unit_value_cp(inventory, context, &delta.item);
    let output_cp = u128::from(output_unit_cp).saturating_mul(u128::from(count));
    if output_cp == 0 {
        return Ok(());
    }
    let input_cp = materials_value_cp(inventory, context, &delta.made_from);
    let max_cp = input_cp.saturating_mul(2);
    if output_cp > max_cp {
        return Err(InventoryError::CraftValueExceeded {
            item: delta.item.clone(),
            output_cp: u64::try_from(output_cp).unwrap_or(u64::MAX),
            max_cp: u64::try_from(max_cp).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}

/// Whether a found gain of `item` is something that exists to be found and a search may turn up:
/// an item of the SRD catalog (`srd_equipment_prices::price_cp`) or of the world file, worth at
/// most [`FOUND_TRINKET_CP`] apiece. A place's thing itself is never taken (nothing records it
/// portable: a well, a gate or a wall stays), money is no item of either (the catalog lists no
/// coin, and a world's coins are not its items), and an item with no known value or an id made up
/// for the find is `unknown_item`, whatever the id says.
fn findable(context: &GainContext<'_>, item: &str) -> bool {
    known_or_catalog_cp(context, item).is_some_and(|value_cp| value_cp <= FOUND_TRINKET_CP)
}

/// What a judgement of a line came to: the changes that stand, in order (none when any entry was
/// refused), and why each entry was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub changes: Vec<InventoryChange>,
    pub refused: Vec<InventoryError>,
    /// The sold items whose payment the model left out or got wrong and code paired with the one
    /// gain by exchange that fed the deal ([`repair_sales`]).
    pub repaired: Vec<String>,
}

/// Pairs a sale with its payment where the model named the deal's parts but not how they join. A
/// gain by exchange that names a sold item in `paid_with` with a count above what the line sells
/// of it (the price or the goods' count put where the sold item's count belongs) names what the
/// line sells instead, since the sale's own entry is what the counts are checked on. A sold item
/// (`sold`) that no gain by exchange names in `paid_with` is paired with the one gain by exchange
/// of the line whose item pays for another gain by exchange of the same line (the coins that buy
/// the goods) and that does not name the sold item: its `paid_with` becomes the sold item and its
/// count. Nothing else is guessed: two such gains, or none, repair nothing, and the sale is
/// refused as it stands. Answers the corrected deltas and the sold items repaired.
fn repair_sales(deltas: &[InventoryDelta]) -> (Vec<InventoryDelta>, Vec<String>) {
    let mut fixed = deltas.to_vec();
    let mut repaired = Vec::new();
    let by_exchange =
        |delta: &InventoryDelta| delta.change > 0 && delta.source == Some(GainSource::Exchange);
    for gain in fixed.iter_mut().filter(|delta| by_exchange(delta)) {
        for named in &mut gain.paid_with {
            let leaving = |delta: &&InventoryDelta| delta.change < 0 && delta.item == named.item;
            let all_sold = deltas
                .iter()
                .filter(leaving)
                .all(|delta| delta.reason == Some(InventoryReason::Sold));
            let sold: u64 = deltas
                .iter()
                .filter(leaving)
                .map(|delta| delta.change.unsigned_abs())
                .sum();
            if all_sold && sold > 0 && named.count > sold {
                named.count = sold;
                if !repaired.contains(&named.item) {
                    repaired.push(named.item.clone());
                }
            }
        }
    }
    for sale in deltas
        .iter()
        .filter(|delta| delta.change < 0 && delta.reason == Some(InventoryReason::Sold))
    {
        let count = sale.change.unsigned_abs();
        let paid = fixed.iter().any(|gain| {
            by_exchange(gain)
                && gain
                    .paid_with
                    .iter()
                    .any(|named| named.item == sale.item && named.count >= count)
        });
        if paid {
            continue;
        }
        let candidates: Vec<usize> = (0..fixed.len())
            .filter(|&index| {
                let gain = &fixed[index];
                by_exchange(gain)
                    && !gain.paid_with.iter().any(|named| named.item == sale.item)
                    && fixed.iter().enumerate().any(|(other, buys)| {
                        other != index
                            && by_exchange(buys)
                            && buys.paid_with.iter().any(|named| named.item == gain.item)
                    })
            })
            .collect();
        if let [index] = candidates[..] {
            fixed[index].paid_with = vec![ItemCount {
                item: sale.item.clone(),
                count,
            }];
            if !repaired.contains(&sale.item) {
                repaired.push(sale.item.clone());
            }
        }
    }
    (fixed, repaired)
}

/// The entries of a judged line as one token for the log: for each entry
/// `item:change:reason:source` and, when given, `:pay=..`, `:make=..`, `:to=..`, `:from=..`,
/// `:where=..`, joined by `;`. Ids and numbers only (a word that is not an id is `?`, and no `why`
/// or other free text is written), and bounded to the first [`LOGGED_ENTRIES`] entries.
pub fn entries_token(deltas: &[InventoryDelta]) -> String {
    let mut entries: Vec<String> = deltas
        .iter()
        .take(LOGGED_ENTRIES)
        .map(|delta| {
            let mut entry = format!(
                "{}:{:+}:{}:{}",
                logged_id(&delta.item),
                delta.change,
                delta.reason.map_or("-", InventoryReason::key),
                delta.source.map_or("-", GainSource::key)
            );
            if !delta.paid_with.is_empty() {
                entry.push_str(&format!(":pay={}", logged_counts(&delta.paid_with)));
            }
            if !delta.made_from.is_empty() {
                entry.push_str(&format!(":make={}", logged_counts(&delta.made_from)));
            }
            for (key, id) in [
                ("to", &delta.to),
                ("from", &delta.giver),
                ("where", &delta.place_thing),
            ] {
                if let Some(id) = id {
                    entry.push_str(&format!(":{key}={}", logged_id(id)));
                }
            }
            entry
        })
        .collect();
    if deltas.len() > LOGGED_ENTRIES {
        entries.push(format!("+{}", deltas.len() - LOGGED_ENTRIES));
    }
    if entries.is_empty() {
        "-".to_owned()
    } else {
        entries.join(";")
    }
}

/// That the loss `delta` has what its reason needs: a kept item is never `used_up`; `lost`,
/// `broken` and `worn_out` say what happened (not blank); `given_away` names a character present
/// who is not the owner. A `sold` loss is checked against its payment with the whole line.
fn check_loss_reason(
    inventory: &Inventory,
    delta: &InventoryDelta,
    context: &GainContext<'_>,
) -> Result<(), InventoryError> {
    let unreasoned = || InventoryError::UnreasonedLoss {
        item: delta.item.clone(),
    };
    let fits = match delta.reason.ok_or_else(unreasoned)? {
        InventoryReason::UsedUp => inventory
            .item(&delta.item)
            .is_none_or(|held| held.usage != ItemUse::Kept),
        InventoryReason::Sold => {
            if inventory.non_sellable.contains(&delta.item) {
                return Err(InventoryError::NotSellable {
                    item: delta.item.clone(),
                });
            }
            true
        }
        InventoryReason::Left => true,
        InventoryReason::Lost | InventoryReason::Broken | InventoryReason::WornOut => {
            nonblank(delta.what_happened.as_ref()).is_some()
        }
        InventoryReason::GivenAway => delta
            .to
            .as_ref()
            .is_some_and(|to| *to != inventory.owner && context.present.contains(to)),
        InventoryReason::Gained => false,
    };
    if fits { Ok(()) } else { Err(unreasoned()) }
}

/// `delta` as one entry of the line: none when it changes nothing, refused when its reason does
/// not fit its direction, a loss has no reason that stands, or (for a loss) it lacks what the
/// reason needs. Whether the counts allow it is judged on the net of the line.
fn entry_of(
    inventory: &Inventory,
    delta: &InventoryDelta,
    context: &GainContext<'_>,
) -> Result<Option<InventoryChange>, InventoryError> {
    let Some(change) = change_of(delta)? else {
        return Ok(None);
    };
    if !matches!(change, InventoryChange::Add { .. }) {
        check_loss_reason(inventory, delta, context)?;
    }
    Ok(Some(change))
}

/// One entry of a judged line: the change it comes to, and the delta it came from.
type Entry<'a> = (InventoryChange, &'a InventoryDelta);

/// The one change `entries`, all of one item, net to: nothing when they cancel, an add when they
/// gain (taking the words of the first add that has them), a consume when every loss among them is
/// used up, otherwise a remove.
fn net_change(entries: &[&Entry<'_>]) -> Option<InventoryChange> {
    let item = entries.first()?.0.item().to_owned();
    let signed: i128 = entries
        .iter()
        .map(|(change, _)| match change {
            InventoryChange::Add { count, .. } => i128::from(*count),
            _ => -i128::from(change.count()),
        })
        .sum();
    let count = u64::try_from(signed.unsigned_abs()).unwrap_or(u64::MAX);
    let why = entries
        .iter()
        .map(|(change, _)| change.why().trim())
        .filter(|why| !why.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    match signed {
        0 => None,
        1.. => {
            let words = entries.iter().find_map(|(change, _)| match change {
                InventoryChange::Add {
                    name: Some(name),
                    look: Some(look),
                    usage,
                    ..
                } => Some((name.clone(), look.clone(), *usage)),
                _ => None,
            });
            Some(InventoryChange::Add {
                item,
                count,
                name: words.as_ref().map(|(name, _, _)| name.clone()),
                look: words.as_ref().map(|(_, look, _)| look.clone()),
                usage: words.and_then(|(_, _, usage)| usage),
                price_cp: None,
                why,
            })
        }
        _ => {
            let all_used_up = entries
                .iter()
                .all(|(change, _)| !matches!(change, InventoryChange::Remove { .. }));
            Some(if all_used_up {
                InventoryChange::Consume { item, count, why }
            } else {
                InventoryChange::Remove { item, count, why }
            })
        }
    }
}

/// The things a gain's source asks to have gone down in the same line, when the source stands:
/// none for `found` and `given`, the listed items for `exchange` and `made`. `Err` when the source
/// is missing or its field does not hold up (no list, a count of zero, a thing not offered, a
/// giver who is not present or is the owner themself). A found gain is never money (a coin item
/// of `inventory`'s, or a standard coin: no thing of a place lists coins) and finds at most
/// [`FOUND_AT_A_THING`].
fn payments_of<'a>(
    inventory: &Inventory,
    delta: &'a InventoryDelta,
    context: &GainContext<'_>,
) -> Result<&'a [ItemCount], ()> {
    let owner = inventory.owner.as_str();
    let listed = |list: &'a [ItemCount]| {
        if list.is_empty() || list.iter().any(|paid| paid.count == 0) {
            Err(())
        } else {
            Ok(list)
        }
    };
    match delta.source.ok_or(())? {
        GainSource::Exchange => listed(&delta.paid_with),
        GainSource::Made => listed(&delta.made_from),
        GainSource::Found if picks_up_lying(context, delta) => Ok(&[]),
        GainSource::Found => match &delta.place_thing {
            Some(thing)
                if context.things.contains(thing)
                    && bag::coin_of(&inventory.items, &delta.item).is_none()
                    && delta.change <= FOUND_AT_A_THING.cast_signed() =>
            {
                Ok(&[])
            }
            _ => Err(()),
        },
        GainSource::Given => match &delta.giver {
            Some(giver) if giver != owner && context.present.contains(giver) => Ok(&[]),
            _ => Err(()),
        },
        GainSource::Gathered => match check_gatherable(inventory, delta, context) {
            Ok(()) => Ok(&[]),
            Err(_) => Err(()),
        },
    }
}

/// Judges the `deltas` of one line against `inventory`. The entries of one item are netted into
/// one signed change (a coin that rises by a sale and falls by a purchase is the difference; an
/// item sold and listed as paid is one decrease), and the net must be possible
/// (`insufficient`, `kept_item`, `missing_words`, ...). Each entry keeps its own reason and source
/// for the checks: a gain whose source does not stand is refused (`unsourced_gain`), a sale with no
/// payment, or a loss with no reason, is refused (`unreasoned_loss`), and so is whatever leaned on
/// it, so an exchange applies both sides or neither. A line applies whole or not at all: when any
/// entry is refused, for any reason, no change stands (`changes` is empty), so a use, a sale or a
/// purchase is never applied by halves. The decreases a gain is paid with count gross
/// (what went down, not the net), and a decrease named by gains is covered once, in order, so two
/// gains cannot be paid for with the same coin. The changes that stand are one per item.
pub fn judge_deltas(
    inventory: &Inventory,
    deltas: &[InventoryDelta],
    context: &GainContext<'_>,
) -> Judged {
    let (fixed, repaired) = repair_sales(deltas);
    let deltas = &fixed[..];
    let mut refused = Vec::new();
    let mut standing: Vec<Entry<'_>> = Vec::new();
    for delta in deltas {
        match entry_of(inventory, delta, context) {
            Ok(Some(change)) => standing.push((change, delta)),
            Ok(None) => {}
            Err(error) => refused.push(error),
        }
    }
    let is_gain = |change: &InventoryChange| matches!(change, InventoryChange::Add { .. });
    // What counts as paying: a coin spent, an input used up, a thing sold.
    let pays = |delta: &InventoryDelta| {
        matches!(
            delta.reason,
            Some(InventoryReason::UsedUp | InventoryReason::Sold)
        )
    };
    let mut items: Vec<&str> = Vec::new();
    for (change, _) in &standing {
        if !items.contains(&change.item()) {
            items.push(change.item());
        }
    }
    let mut alive = vec![true; standing.len()];
    loop {
        let mut changed = false;
        // The net of each item must be possible; if it is not, every entry of the item goes.
        for item in &items {
            let entries: Vec<&Entry<'_>> = standing
                .iter()
                .zip(&alive)
                .filter(|((change, _), live)| **live && change.item() == *item)
                .map(|(entry, _)| entry)
                .collect();
            let Some(net) = net_change(&entries) else {
                continue;
            };
            if let Err(error) = apply_changes(inventory, std::slice::from_ref(&net)) {
                for (index, (change, _)) in standing.iter().enumerate() {
                    if change.item() == *item {
                        alive[index] = false;
                    }
                }
                refused.push(error);
                changed = true;
            }
        }
        let decreases: BTreeMap<&str, u64> = standing
            .iter()
            .zip(&alive)
            .filter(|((change, delta), live)| **live && !is_gain(change) && pays(delta))
            .fold(BTreeMap::new(), |mut gone, ((change, _), _)| {
                let total = gone.entry(change.item()).or_default();
                *total = u64::saturating_add(*total, change.count());
                gone
            });
        let mut owed: BTreeMap<&str, u64> = BTreeMap::new();
        // What the line finds at each thing of the place, all its found gains together.
        let mut found: BTreeMap<&str, u64> = BTreeMap::new();
        for (index, (change, delta)) in standing.iter().enumerate() {
            if !alive[index] || !is_gain(change) {
                continue;
            }
            // Picking back up what lies here is the item's own way back: no search, no bound.
            let found_at = delta
                .place_thing
                .as_deref()
                .filter(|_| delta.source == Some(GainSource::Found))
                .filter(|_| !picks_up_lying(context, delta));
            let heap = found_at.is_some_and(|thing| {
                found
                    .get(thing)
                    .copied()
                    .unwrap_or_default()
                    .saturating_add(change.count())
                    > FOUND_AT_A_THING
            });
            // A thing already searched to a find yields nothing more.
            if found_at.is_some_and(|thing| context.searched.iter().any(|done| done == thing)) {
                alive[index] = false;
                changed = true;
                refused.push(InventoryError::UnsourcedGain {
                    item: delta.item.clone(),
                });
                continue;
            }
            if found_at.is_some() && !findable(context, &delta.item) {
                alive[index] = false;
                changed = true;
                refused.push(InventoryError::UnknownItem {
                    owner: inventory.owner.clone(),
                    item: delta.item.clone(),
                });
                continue;
            }
            if delta.source == Some(GainSource::Gathered)
                && let Err(error) = check_gatherable(inventory, delta, context)
            {
                alive[index] = false;
                changed = true;
                refused.push(error);
                continue;
            }
            if delta.source == Some(GainSource::Made)
                && let Err(error) = check_craft_value(inventory, delta, change.count(), context)
            {
                alive[index] = false;
                changed = true;
                refused.push(error);
                continue;
            }
            let covered = !heap
                && payments_of(inventory, delta, context).is_ok_and(|payments| {
                    payments.iter().all(|paid| {
                        let total = owed
                            .get(paid.item.as_str())
                            .copied()
                            .unwrap_or_default()
                            .saturating_add(paid.count);
                        decreases
                            .get(paid.item.as_str())
                            .is_some_and(|gone| *gone >= total)
                    })
                });
            if covered {
                if let Some(thing) = found_at {
                    let at = found.entry(thing).or_default();
                    *at = at.saturating_add(change.count());
                }
                for paid in delta.paid_with.iter().chain(&delta.made_from) {
                    let owed_now = owed.entry(paid.item.as_str()).or_default();
                    *owed_now = owed_now.saturating_add(paid.count);
                }
            } else {
                alive[index] = false;
                changed = true;
                refused.push(InventoryError::UnsourcedGain {
                    item: delta.item.clone(),
                });
            }
        }
        // A sale goes down only together with a gain by exchange that names it as paid.
        for (index, (change, delta)) in standing.iter().enumerate() {
            if !alive[index] || is_gain(change) || delta.reason != Some(InventoryReason::Sold) {
                continue;
            }
            let paid = standing.iter().zip(&alive).any(|((gain, by), live)| {
                *live
                    && is_gain(gain)
                    && by.source == Some(GainSource::Exchange)
                    && by
                        .paid_with
                        .iter()
                        .any(|named| named.item == change.item() && named.count >= change.count())
            });
            if !paid {
                alive[index] = false;
                changed = true;
                refused.push(InventoryError::UnreasonedLoss {
                    item: delta.item.clone(),
                });
            }
        }
        if !changed {
            break;
        }
    }
    let changes = if refused.is_empty() {
        items
            .iter()
            .filter_map(|item| {
                let entries: Vec<&Entry<'_>> = standing
                    .iter()
                    .filter(|(change, _)| change.item() == *item)
                    .collect();
                net_change(&entries)
            })
            .collect()
    } else {
        Vec::new()
    };
    Judged {
        changes,
        refused,
        repaired,
    }
}
