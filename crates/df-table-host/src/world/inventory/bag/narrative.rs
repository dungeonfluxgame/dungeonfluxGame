//! Storyteller-driven narrative inventory and coin synchronization (`V-STATE01`).

use std::sync::Arc;

use df_rules::coins::{Coins, Denomination, Price};
use df_rules::srd_equipment_prices::Weight;

use super::coins::{coins_in, gaining_coins, purse_cp, purse_of};
use super::trade::why_id;
use super::weight::settle_stowed;
use crate::blocking::run_blocking;
use crate::state::AppState;
use crate::world::inventory::routes::record_changed;
use crate::world::inventory::{
    ChangeKind, InventoryApplied, InventoryChange, InventoryError, ItemUse, apply_changes,
    operations, store,
};

/// Summary of one narrative inventory & coin synchronization applied to a hero's authoritative
/// [`Inventory`](crate::world::inventory::Inventory) (`V-STATE01`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NarrativeInventoryApplied {
    pub before_cp: u64,
    pub after_cp: u64,
    pub added_items: usize,
    pub removed_items: usize,
}

fn narrative_item_slug(name: &str) -> String {
    let candidate = why_id(name);
    if df_content::world_bible::is_valid_id(&candidate) {
        candidate
    } else {
        "story-item".to_owned()
    }
}

/// Applies a Storyteller-emitted coin delta (clamped so coins never drop below 0) and item
/// additions/removals atomically to `owner`'s authoritative `WorldBook` inventory (`V-STATE01`).
pub(crate) async fn apply_narrative_delta(
    app: &Arc<AppState>,
    owner: &str,
    coin_delta_cp: i64,
    add_items: Vec<(String, u64)>,
    remove_items: Vec<(String, u64)>,
) -> Result<NarrativeInventoryApplied, InventoryError> {
    if !app.world_book().snapshot().inventories.contains_key(owner) {
        let _ = crate::creation::hydrate_missing_hero_inventory(app, owner).await;
    }
    let book = store::inventory_book(app);
    let owner_id = owner.to_owned();
    let (changed, summary) = run_blocking(
        move || {
            operations::take_in_or_create(&book, &owner_id, |initial| {
                let mut current = initial.clone();
                let mut applied_all: Vec<InventoryApplied> = Vec::new();
                let generous_capacity = Weight::pounds(1_000_000);
                let before_cp = purse_cp(&current.owner, &current.items)?;

                if coin_delta_cp > 0 {
                    let gain_cp = coin_delta_cp.unsigned_abs();
                    let gp = gain_cp / 100;
                    let sp = (gain_cp % 100) / 10;
                    let cp = gain_cp % 10;
                    for (denom, count) in [
                        (Denomination::Gp, gp),
                        (Denomination::Sp, sp),
                        (Denomination::Cp, cp),
                    ] {
                        if count == 0 {
                            continue;
                        }
                        let (next, applied, _) = gaining_coins(
                            &current,
                            (denom, count),
                            "narrative",
                            generous_capacity,
                        )?;
                        current = next;
                        applied_all.extend(applied);
                    }
                } else if coin_delta_cp < 0 {
                    let spend_cp = coin_delta_cp.unsigned_abs().min(before_cp);
                    if spend_cp > 0 {
                        let purse = purse_of(&current.owner, coins_in(&current.items))?;
                        let after_purse = purse
                            .subtract(Price::from_copper(spend_cp))
                            .unwrap_or_else(|_| {
                                Coins::from_copper(before_cp.saturating_sub(spend_cp))
                            });
                        for denom in Denomination::ALL {
                            let target = after_purse.count(denom);
                            let mut assigned_first = false;
                            for item in current
                                .items
                                .iter_mut()
                                .filter(|item| item.coin == Some(denom))
                            {
                                let next_count = if !assigned_first {
                                    assigned_first = true;
                                    target
                                } else {
                                    0
                                };
                                if item.count != next_count {
                                    let before = item.count;
                                    item.count = next_count;
                                    applied_all.push(InventoryApplied {
                                        owner: current.owner.clone(),
                                        item: item.id.clone(),
                                        kind: if next_count > before {
                                            ChangeKind::Add
                                        } else {
                                            ChangeKind::Remove
                                        },
                                        before,
                                        after: next_count,
                                        why: "narrative".to_owned(),
                                    });
                                }
                            }
                            if !assigned_first && target > 0 {
                                let (next, applied, _) = gaining_coins(
                                    &current,
                                    (denom, target),
                                    "narrative change",
                                    generous_capacity,
                                )?;
                                current = next;
                                applied_all.extend(applied);
                            }
                        }
                    }
                }

                let mut added_items = 0_usize;
                for (raw_name, qty) in add_items {
                    let trimmed = raw_name.trim();
                    if trimmed.is_empty() || qty == 0 {
                        continue;
                    }
                    let slug = narrative_item_slug(trimmed);
                    let existing_id = current
                        .items
                        .iter()
                        .find(|item| {
                            item.coin.is_none()
                                && (item.name.eq_ignore_ascii_case(trimmed) || item.id == slug)
                        })
                        .map(|item| item.id.clone());
                    let item_id = existing_id.unwrap_or(slug);
                    if current
                        .item(&item_id)
                        .is_some_and(|existing| existing.coin.is_some())
                    {
                        continue;
                    }
                    let change = InventoryChange::Add {
                        item: item_id,
                        count: qty,
                        name: Some(trimmed.to_owned()),
                        look: Some(format!("{trimmed}, acquired in story.")),
                        usage: Some(ItemUse::Consumed),
                        price_cp: None,
                        why: "narrative".to_owned(),
                    };
                    if let Ok((next, applied)) = apply_changes(&current, &[change]) {
                        current = next;
                        applied_all.extend(applied);
                        added_items += 1;
                    }
                }

                let mut removed_items = 0_usize;
                for (raw_name, qty) in remove_items {
                    let trimmed = raw_name.trim();
                    if trimmed.is_empty() || qty == 0 {
                        continue;
                    }
                    let slug = narrative_item_slug(trimmed);
                    let existing = current.items.iter().find(|item| {
                        item.coin.is_none()
                            && item.count > 0
                            && (item.name.eq_ignore_ascii_case(trimmed) || item.id == slug)
                    });
                    let Some((item_id, held_count)) =
                        existing.map(|item| (item.id.clone(), item.count))
                    else {
                        continue;
                    };
                    let take = qty.min(held_count);
                    if take == 0 {
                        continue;
                    }
                    let change = InventoryChange::Remove {
                        item: item_id,
                        count: take,
                        why: "narrative".to_owned(),
                    };
                    if let Ok((next, applied)) = apply_changes(&current, &[change]) {
                        current = next;
                        applied_all.extend(applied);
                        removed_items += 1;
                    }
                }

                settle_stowed(&mut current)?;
                current.check()?;
                let after_cp = purse_cp(&current.owner, &current.items)?;
                Ok((
                    current,
                    applied_all,
                    NarrativeInventoryApplied {
                        before_cp,
                        after_cp,
                        added_items,
                        removed_items,
                    },
                ))
            })
        },
        InventoryError::Stopped,
    )
    .await?;
    record_changed(app, &changed);
    Ok(summary)
}
