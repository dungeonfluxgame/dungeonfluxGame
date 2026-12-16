//! Pure inventory validation, attunement, atomic batch application, transfer, and exchange rules.

use super::bag;
use super::request::{InventoryError, OwnerSummary};
use super::types::{
    ChangeKind, Inventory, InventoryApplied, InventoryChange, InventoryItem, ItemCount, ItemUse,
    MAX_ATTUNEMENT_SLOTS, OwnerKind, SCHEMA, check_item_id, check_owner, nonblank,
};

impl Inventory {
    /// The inventory of `owner`, checked: ids in the grammar, no item twice, words not blank.
    pub fn new(
        owner: &str,
        kind: OwnerKind,
        items: Vec<InventoryItem>,
    ) -> Result<Self, InventoryError> {
        let inventory = Self {
            schema: SCHEMA,
            owner: owner.to_owned(),
            kind,
            items,
            stowed: Vec::new(),
            attuned: Vec::new(),
            non_sellable: Vec::new(),
        };
        inventory.check()?;
        Ok(inventory)
    }

    /// Checks what a stored or sent inventory must hold.
    pub fn check(&self) -> Result<(), InventoryError> {
        if self.schema != SCHEMA {
            return Err(InventoryError::InvalidSchema {
                schema: self.schema,
            });
        }
        check_owner(&self.owner)?;
        for (index, item) in self.items.iter().enumerate() {
            check_item_id(&item.id)?;
            if self.items[..index].iter().any(|seen| seen.id == item.id) {
                return Err(InventoryError::DuplicateItem {
                    item: item.id.clone(),
                });
            }
            if item.name.trim().is_empty() || item.look.trim().is_empty() {
                return Err(InventoryError::MissingWords {
                    item: item.id.clone(),
                });
            }
        }
        for stowed in &self.stowed {
            let held = |id: &str| self.item(id).map_or(0, |item| item.count);
            let put_away: u64 = self
                .stowed
                .iter()
                .filter(|other| other.item == stowed.item)
                .map(|other| other.count)
                .sum();
            if stowed.count == 0 || held(&stowed.container) == 0 || put_away > held(&stowed.item) {
                return Err(InventoryError::InvalidItem {
                    item: stowed.item.clone(),
                });
            }
        }
        if self.attuned.len() > MAX_ATTUNEMENT_SLOTS {
            return Err(InventoryError::AttunementLimit {
                owner: self.owner.clone(),
                limit: MAX_ATTUNEMENT_SLOTS,
            });
        }
        for (index, item) in self.attuned.iter().enumerate() {
            if self.attuned[..index].iter().any(|seen| seen == item) {
                return Err(InventoryError::AlreadyAttuned {
                    owner: self.owner.clone(),
                    item: item.clone(),
                });
            }
            if self.item(item).is_none_or(|held| held.count == 0) {
                return Err(InventoryError::UnknownItem {
                    owner: self.owner.clone(),
                    item: item.clone(),
                });
            }
        }
        Ok(())
    }

    /// Attunes the owner to a held item `item`, enforcing the SRD 5.2.1 cap of
    /// [`MAX_ATTUNEMENT_SLOTS`] (3) attuned items (p. 221).
    pub fn attune(&self, item: &str) -> Result<Self, InventoryError> {
        check_item_id(item)?;
        if self.item(item).is_none_or(|held| held.count == 0) {
            return Err(InventoryError::UnknownItem {
                owner: self.owner.clone(),
                item: item.to_owned(),
            });
        }
        if self.attuned.iter().any(|held| held == item) {
            return Err(InventoryError::AlreadyAttuned {
                owner: self.owner.clone(),
                item: item.to_owned(),
            });
        }
        if self.attuned.len() >= MAX_ATTUNEMENT_SLOTS {
            return Err(InventoryError::AttunementLimit {
                owner: self.owner.clone(),
                limit: MAX_ATTUNEMENT_SLOTS,
            });
        }
        let mut after = self.clone();
        after.attuned.push(item.to_owned());
        Ok(after)
    }

    /// Ends attunement to `item`.
    pub fn unattune(&self, item: &str) -> Result<Self, InventoryError> {
        if !self.attuned.iter().any(|held| held == item) {
            return Err(InventoryError::NotAttuned {
                owner: self.owner.clone(),
                item: item.to_owned(),
            });
        }
        let mut after = self.clone();
        after.attuned.retain(|held| held != item);
        Ok(after)
    }

    /// The owner's row of the index of owners: its kind and how many items and units it holds.
    pub(crate) fn summary(&self) -> OwnerSummary {
        OwnerSummary {
            owner: self.owner.clone(),
            kind: self.kind,
            items: self.items.len(),
            units: self
                .items
                .iter()
                .fold(0, |units, item| units.saturating_add(item.count)),
        }
    }

    /// The item `id`, if the owner holds it (a count of zero included).
    pub fn item(&self, id: &str) -> Option<&InventoryItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The items of which the owner has at least one.
    pub fn held(&self) -> impl Iterator<Item = &InventoryItem> {
        self.items.iter().filter(|item| item.count > 0)
    }
}

/// `inventory` after `changes`, and each change as it was taken. Refused whole, with nothing
/// changed, when the batch is empty, names an item twice, has an item that is not an id, a count of
/// zero or one that overflows, takes more of an item than the owner has or an item they do not
/// hold, or adds an item they do not hold without its words.
pub fn apply_changes(
    inventory: &Inventory,
    changes: &[InventoryChange],
) -> Result<(Inventory, Vec<InventoryApplied>), InventoryError> {
    if changes.is_empty() {
        return Err(InventoryError::EmptyBatch);
    }
    let mut after = inventory.clone();
    let mut applied = Vec::with_capacity(changes.len());
    for (index, change) in changes.iter().enumerate() {
        let id = change.item();
        check_item_id(id)?;
        if changes[..index].iter().any(|seen| seen.item() == id) {
            return Err(InventoryError::DuplicateItem {
                item: id.to_owned(),
            });
        }
        let count = change.count();
        if count == 0 {
            return Err(InventoryError::ZeroCount {
                item: id.to_owned(),
            });
        }
        let held = after.items.iter_mut().find(|item| item.id == id);
        let (before, now) = match (change, held) {
            (InventoryChange::Add { .. }, Some(item)) => {
                let before = item.count;
                item.count = before
                    .checked_add(count)
                    .ok_or_else(|| InventoryError::Overflow {
                        owner: inventory.owner.clone(),
                        item: id.to_owned(),
                    })?;
                (before, item.count)
            }
            (
                InventoryChange::Add {
                    name,
                    look,
                    usage,
                    price_cp,
                    ..
                },
                None,
            ) => {
                let (Some(name), Some(look)) = (nonblank(name.as_ref()), nonblank(look.as_ref()))
                else {
                    return Err(InventoryError::MissingWords {
                        item: id.to_owned(),
                    });
                };
                after.items.push(InventoryItem {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    look: look.to_owned(),
                    usage: usage.unwrap_or_default(),
                    count,
                    price_cp: *price_cp,
                    coin: None,
                });
                (0, count)
            }
            (_, None) => {
                return Err(InventoryError::UnknownItem {
                    owner: inventory.owner.clone(),
                    item: id.to_owned(),
                });
            }
            (_, Some(item)) => {
                if matches!(change, InventoryChange::Consume { .. }) && item.usage == ItemUse::Kept
                {
                    return Err(InventoryError::KeptItem {
                        owner: inventory.owner.clone(),
                        item: id.to_owned(),
                    });
                }
                let before = item.count;
                item.count =
                    before
                        .checked_sub(count)
                        .ok_or_else(|| InventoryError::Insufficient {
                            owner: inventory.owner.clone(),
                            item: id.to_owned(),
                            have: before,
                            asked: count,
                        })?;
                (before, item.count)
            }
        };
        applied.push(InventoryApplied {
            owner: inventory.owner.clone(),
            item: id.to_owned(),
            kind: change.kind(),
            before,
            after: now,
            why: change.why().trim().to_owned(),
        });
    }
    bag::settle_stowed(&mut after)?;
    let held_ids: Vec<String> = after
        .items
        .iter()
        .filter(|item| item.count > 0)
        .map(|item| item.id.clone())
        .collect();
    after.attuned.retain(|id| held_ids.contains(id));
    Ok((after, applied))
}

/// `count` of `item` moved from `from` to `to`: both inventories after it, and what each side came
/// to. The receiver gains the item with the giver's words when it did not hold it. Refused whole
/// when the owners are the same, or the giver cannot give that much.
pub fn transfer(
    from: &Inventory,
    to: &Inventory,
    (item, count): (&str, u64),
    why: &str,
) -> Result<(Inventory, Inventory, Vec<InventoryApplied>), InventoryError> {
    if from.owner == to.owner {
        return Err(InventoryError::SameOwner {
            owner: from.owner.clone(),
        });
    }
    let taken = InventoryChange::Remove {
        item: item.to_owned(),
        count,
        why: why.to_owned(),
    };
    let (from_after, mut out) = apply_changes(from, &[taken])?;
    let words = from.item(item).ok_or_else(|| InventoryError::UnknownItem {
        owner: from.owner.clone(),
        item: item.to_owned(),
    })?;
    let given = InventoryChange::Add {
        item: item.to_owned(),
        count,
        name: Some(words.name.clone()),
        look: Some(words.look.clone()),
        usage: Some(words.usage),
        // The price goes with the thing.
        price_cp: words.price_cp,
        why: why.to_owned(),
    };
    if let Some(held) = to.item(item)
        && held.coin != words.coin
    {
        return Err(InventoryError::CoinMismatch {
            owner: to.owner.clone(),
            item: item.to_owned(),
        });
    }
    let (mut to_after, mut received) = apply_changes(to, &[given])?;
    // Money stays money: a coin the receiver did not hold arrives as that coin.
    if let Some(arrived) = to_after.items.iter_mut().find(|held| held.id == item) {
        arrived.coin = words.coin;
    }
    // Non-sellable items stay non-sellable across transfers (blocks transfer-laundering).
    if from.non_sellable.iter().any(|id| id == item)
        && !to_after.non_sellable.iter().any(|id| id == item)
    {
        to_after.non_sellable.push(item.to_owned());
    }
    out[0].kind = ChangeKind::TransferOut;
    received[0].kind = ChangeKind::TransferIn;
    out.extend(received);
    Ok((from_after, to_after, out))
}

/// A deal between two inventories, both sides or neither: each item and count of `a_gives` moves
/// from `a` to `b` and each of `b_gives` from `b` to `a`, one [`transfer`] each, in order. An
/// agreed deal and a purchase both settle through it.
pub fn exchange(
    (a, a_gives): (&Inventory, &[ItemCount]),
    (b, b_gives): (&Inventory, &[ItemCount]),
    why: &str,
) -> Result<(Inventory, Inventory, Vec<InventoryApplied>), InventoryError> {
    let (mut first, mut second) = (a.clone(), b.clone());
    let mut applied = Vec::new();
    for named in a_gives {
        let (from, to, moved) = transfer(&first, &second, (named.item.as_str(), named.count), why)?;
        (first, second) = (from, to);
        applied.extend(moved);
    }
    for named in b_gives {
        let (from, to, moved) = transfer(&second, &first, (named.item.as_str(), named.count), why)?;
        (second, first) = (from, to);
        applied.extend(moved);
    }
    Ok((first, second, applied))
}
